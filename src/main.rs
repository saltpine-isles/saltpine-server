//! Saltpine for several people: this serves the game and keeps the one world they share.
//!   node engine/tools/join.mjs site art && cargo run --release          then http://localhost:8742
//! It answers nobody but this machine until it is told more. All settings are in the environment: see README.md.
#![deny(unsafe_code)]
mod door;
mod game;
mod http;
mod site;
mod store;
mod wire;

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::File,
    io::{Read, Write},
    net::{IpAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc::channel,
    },
    thread,
    time::Duration,
};

pub struct Settings {
    pub hosts: BTreeSet<String>,
    /// names of other programs behind the same proxy, and their titles: for them this server only minds the door
    pub beside: BTreeMap<String, String>,
    pub from: Vec<Net>,
    pub proxy: bool,
    pub packs: PathBuf,
}
/// 10.0.0.0/24, or one address
pub struct Net(IpAddr, u32);
impl Net {
    fn read(t: &str) -> Result<Self, String> {
        let (a, n) = t.split_once('/').map_or((t, None), |(a, n)| (a, Some(n)));
        let a: IpAddr = a.parse().map_err(|_| format!("FROM: {t} is no network"))?;
        let most = if a.is_ipv4() { 32 } else { 128 };
        let n = n.map_or(Some(most), |n| n.parse().ok()).filter(|n| *n <= most).ok_or(format!("FROM: {t} is no network"))?;
        Ok(Self(a, n))
    }
    pub fn holds(&self, a: IpAddr) -> bool {
        match (self.0, a) {
            (IpAddr::V4(x), IpAddr::V4(y)) => (x.to_bits() ^ y.to_bits()).checked_shr(32 - self.1).unwrap_or(0) == 0,
            (IpAddr::V6(x), IpAddr::V6(y)) => (x.to_bits() ^ y.to_bits()).checked_shr(128 - self.1).unwrap_or(0) == 0,
            _ => false,
        }
    }
}
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
/// Bytes nobody can guess
pub fn chance<const N: usize>() -> [u8; N] {
    static HAT: OnceLock<File> = OnceLock::new();
    let mut b = [0; N];
    HAT.get_or_init(|| File::open("/dev/urandom").expect("/dev/urandom")).read_exact(&mut b).expect("chance");
    b
}

static STOP: AtomicBool = AtomicBool::new(false);
/// Being told to stop only sets a flag; the game looks at it ten times a second and keeps the world before it ends
#[allow(unsafe_code)]
fn listen_for_stop() {
    unsafe extern "C" {
        fn signal(number: i32, f: extern "C" fn(i32)) -> usize;
    }
    extern "C" fn stop(_: i32) {
        STOP.store(true, Ordering::Relaxed)
    }
    // SAFETY: C's own function, as declared in signal.h; setting a flag is all a handler may safely do, and all this one does
    unsafe {
        signal(15, stop);
        signal(2, stop);
    }
}

fn setting(k: &str) -> Option<String> {
    env::var(k).ok().filter(|v| !v.is_empty())
}
fn list(k: &str) -> Vec<String> {
    setting(k).unwrap_or_default().split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect()
}

fn main() -> ExitCode {
    let port = setting("PORT").and_then(|p| p.parse().ok()).unwrap_or(8742);
    if env::args().nth(1).as_deref() == Some("--health") {
        return if healthy(port).is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    match run(port) {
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

fn run(port: u16) -> Result<(), String> {
    let on = |k: &str| setting(k).is_none_or(|v| v != "0");
    let place = |k: &str, or: &str| setting(k).map_or_else(|| PathBuf::from(or), PathBuf::from);
    let mut offer = list("OFFER");
    if offer.is_empty() {
        offer = ["above", "walk", "workshop", "wardrobe"].map(String::from).into();
    }
    let (word, mut admin) = (setting("WORD").unwrap_or_default(), setting("ADMIN").unwrap_or_default());
    if !word.is_empty() && word == admin {
        println!("CAREFUL: ADMIN is the same as WORD, which would make every player an admin. It is left out");
        admin.clear();
    }
    let settings = Settings {
        hosts: ["localhost", "127.0.0.1", "[::1]"].map(String::from).into_iter().chain(list("HOSTS").iter().map(|h| h.to_lowercase())).collect(),
        beside: list("BESIDE").iter().map(|b| b.split_once('=').unwrap_or((b, b))).map(|(n, t)| (n.trim().to_lowercase(), t.trim().to_owned())).collect(),
        from: list("FROM").iter().map(|n| Net::read(n)).collect::<Result<_, _>>()?,
        proxy: setting("PROXY").as_deref() == Some("1"),
        packs: place("PACKS", "packs"),
    };
    if let Some(n) = settings.beside.keys().find(|n| settings.hosts.contains(*n)) {
        return Err(format!("BESIDE: {n} is the game's own name already"));
    }
    let site = Arc::new(site::Site::read(&place("SITE", "site"), &settings.packs, on("ART"), &offer)?);
    let data = place("DATA", "data");
    let cabinet = store::Cabinet::open(&data).map_err(|e| format!("Cannot keep a world in {}: {e}", data.display()))?;
    let fog = on("FOG");
    let options = game::Options { bring: on("BRING"), most: setting("SEA").and_then(|v| v.parse().ok()).unwrap_or(4), fog, take: setting("TAKE").map_or(!fog, |v| v == "1"), admins: !admin.is_empty() };

    listen_for_stop();
    let (game, orders) = channel();
    let (ready, opened) = channel();
    let s = site.clone();
    let world = thread::Builder::new().name("game".into()).stack_size(8 << 20).spawn(move || game::run(s, cabinet, options, orders, ready, &STOP)).map_err(|e| e.to_string())?;
    opened.recv().map_err(|_| "The game did not start")??;

    // a machine without IPv6 has the second
    let tcp = TcpListener::bind(("::", port)).or_else(|_| TcpListener::bind(("0.0.0.0", port))).map_err(|e| format!("Port {port}: {e}"))?;
    println!(
        "Saltpine {} on http://localhost:{port} · answers to {}{}{}{}{}{}{}{}",
        site.build,
        settings.hosts.iter().cloned().collect::<Vec<_>>().join(", "),
        if settings.beside.is_empty() { String::new() } else { format!(" · minds the door of {}", settings.beside.keys().cloned().collect::<Vec<_>>().join(", ")) },
        if settings.from.is_empty() { String::new() } else { format!(" · from {}", list("FROM").join(",")) },
        if word.is_empty() { "" } else { " · asks for its word" },
        if !admin.is_empty() { " · has admins" } else if word.is_empty() { "" } else { " · worlds are locked: set ADMIN, another word, for whoever looks after them" },
        if fog { " · with fog" } else { "" },
        if site.art { "" } else { " · the base game alone" },
        if site.packs.is_empty() { String::new() } else { format!(" · art: {}", site.packs.join(", ")) },
    );
    if settings.proxy && word.chars().count() < 8 {
        println!("{}", if word.is_empty() { "CAREFUL: behind a proxy, and no WORD: whoever finds this server can play and delete the world" } else { "CAREFUL: WORD is short enough to be guessed. Take 12 letters or more" });
    }
    if settings.proxy && !admin.is_empty() && admin.chars().count() < 12 {
        println!("CAREFUL: ADMIN is short enough to be guessed. Take 12 letters or more");
    }
    let server = Arc::new(http::Server {
        door: door::Door::new(word, admin, &data),
        settings,
        site,
        game,
        pages: AtomicUsize::new(0),
        next: AtomicU32::new(1),
        guests: AtomicUsize::new(0),
        friends: AtomicUsize::new(0),
    });
    thread::spawn(move || {
        for c in tcp.incoming() {
            match c {
                Ok(c) if http::room(&server) => {
                    let s = server.clone();
                    let _ = thread::Builder::new().stack_size(256 << 10).spawn(move || http::serve(&s, c)); // no thread to be had: the line is cut
                }
                Ok(_) => {}
                Err(_) => thread::sleep(Duration::from_millis(50)), // too many files open, most likely: it passes
            }
        }
    });
    // stopping keeps everything up to that moment
    let fine = world.join().is_ok() && STOP.load(Ordering::Relaxed);
    std::process::exit(if fine { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn networks() {
        let holds = |n: &str, a: &str| Net::read(n).unwrap().holds(a.parse().unwrap());
        assert!(holds("10.0.0.0/8", "10.200.1.1") && !holds("10.0.0.0/8", "11.0.0.1") && holds("1.2.3.4", "1.2.3.4") && !holds("1.2.3.4", "1.2.3.5"));
        assert!(holds("0.0.0.0/0", "9.9.9.9") && holds("fd00::/8", "fd12::1") && !holds("fd00::/8", "fe80::1") && !holds("0.0.0.0/0", "::1"));
        assert!(holds("198.51.100.0/25", "198.51.100.127") && !holds("198.51.100.0/25", "198.51.100.128"));
        for bad in ["10.0.0.0/33", "x", "", "10.0.0.0/", "10.0.0.0/-1"] {
            assert!(Net::read(bad).is_err(), "{bad}");
        }
    }
}
