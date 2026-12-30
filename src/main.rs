//! Saltpine for several people: this serves the game and keeps the one world they share.
//!   node engine/tools/join.mjs site art && cargo run --release          then http://localhost:8742
//! It answers nobody but this machine until it is told more. All settings are in the environment: see README.md.
mod game;
mod http;
mod site;
mod store;

use axum::{Router, serve::ListenerExt};
use std::{
    collections::BTreeSet,
    env,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex, atomic::{AtomicU32, AtomicUsize}, mpsc},
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, signal::unix::{SignalKind, signal}, sync::oneshot};

pub struct Settings {
    pub port: u16,
    pub hosts: BTreeSet<String>,
    pub from: Vec<ipnet::IpNet>,
    pub word: String,
    pub proxy: bool,
    pub packs: PathBuf,
}
fn setting(k: &str) -> Option<String> {
    env::var(k).ok().filter(|v| !v.is_empty())
}
fn list(k: &str) -> Vec<String> {
    setting(k).unwrap_or_default().split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect()
}
fn network(n: &str) -> Result<ipnet::IpNet, String> {
    n.parse().or_else(|_| n.parse::<std::net::IpAddr>().map(Into::into)).map_err(|_| format!("FROM: {n} is no network"))
}

#[tokio::main]
async fn main() -> ExitCode {
    let port = setting("PORT").and_then(|p| p.parse().ok()).unwrap_or(8742);
    if env::args().nth(1).as_deref() == Some("--health") {
        return if healthy(port).is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    match run(port).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
/// For Docker: does the server on this machine answer?
fn healthy(port: u16) -> Option<()> {
    let mut c = TcpStream::connect(("127.0.0.1", port)).ok()?;
    c.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
    c.write_all(b"GET /api/hello HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").ok()?;
    let mut b = [0; 12];
    c.read_exact(&mut b).ok()?;
    (&b == b"HTTP/1.1 200").then_some(())
}

async fn run(port: u16) -> Result<(), String> {
    let on = |k: &str| setting(k).is_none_or(|v| v != "0");
    let place = |k: &str, or: &str| setting(k).map_or_else(|| PathBuf::from(or), PathBuf::from);
    let mut offer = list("OFFER");
    if offer.is_empty() {
        offer = ["above", "walk", "workshop", "wardrobe"].map(String::from).into();
    }
    let settings = Settings {
        port,
        hosts: ["localhost", "127.0.0.1", "[::1]"].map(String::from).into_iter().chain(list("HOSTS").iter().map(|h| h.to_lowercase())).collect(),
        from: list("FROM").iter().map(|n| network(n)).collect::<Result<_, _>>()?,
        word: setting("WORD").unwrap_or_default(),
        proxy: setting("PROXY").as_deref() == Some("1"),
        packs: place("PACKS", "packs"),
    };
    let site = Arc::new(site::Site::read(&place("SITE", "site"), &settings.packs, on("ART"), &offer)?);
    let data = place("DATA", "data");
    let cabinet = store::Cabinet::open(&data).map_err(|e| format!("Cannot keep a world in {}: {e}", data.display()))?;
    let fog = on("FOG");
    let options = serde_json::json!({
        "bring": on("BRING"), "most": setting("SEA").and_then(|v| v.parse::<u32>().ok()).unwrap_or(4), "code": site.build,
        "fog": fog, "take": setting("TAKE").map_or(!fog, |v| v == "1"),
    });

    let (game, orders) = mpsc::channel();
    let (ready, opened) = oneshot::channel();
    let (s, kit) = (site.clone(), site.art);
    std::thread::Builder::new().name("game".into()).stack_size(8 << 20).spawn(move || game::run(s, cabinet, options, kit, orders, ready)).map_err(|e| e.to_string())?;
    opened.await.map_err(|_| "The game did not start")??;

    let mut tcp = TcpListener::bind(("::", port)).await;
    if tcp.is_err() {
        tcp = TcpListener::bind(("0.0.0.0", port)).await; // a machine without IPv6
    }
    let tcp = tcp.map_err(|e| format!("Port {port}: {e}"))?.tap_io(|c| drop(c.set_nodelay(true)));
    println!(
        "Saltpine {} on http://localhost:{port} · answers to {}{}{}{}{}{}",
        site.build,
        settings.hosts.iter().cloned().collect::<Vec<_>>().join(", "),
        if settings.from.is_empty() { String::new() } else { format!(" · from {}", list("FROM").join(",")) },
        if settings.word.is_empty() { "" } else { " · asks for its word" },
        if fog { " · with fog" } else { "" },
        if site.art { "" } else { " · the base game alone" },
        if site.packs.is_empty() { String::new() } else { format!(" · art: {}", site.packs.join(", ")) },
    );
    let server = Arc::new(http::Server {
        pass: http::hash(&format!("saltpine {}", settings.word)),
        settings,
        site,
        game: game.clone(),
        open: Arc::new(AtomicUsize::new(0)),
        next: AtomicU32::new(1),
        tries: Mutex::new((0., Instant::now())),
    });
    let app = Router::new().fallback(http::serve).with_state(server).into_make_service_with_connect_info::<SocketAddr>();

    let (mut term, mut int) = (signal(SignalKind::terminate()).unwrap(), signal(SignalKind::interrupt()).unwrap());
    tokio::select! {
        r = axum::serve(tcp, app) => r.map_err(|e| e.to_string())?,
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    // stopping keeps everything up to this moment
    let (done, kept) = oneshot::channel();
    let _ = game.send(Order::Stop(done));
    let _ = kept.await;
    // open pages have no end of their own
    std::process::exit(0)
}
use game::Order;
