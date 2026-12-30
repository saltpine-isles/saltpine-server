//! Who may come in, and what they get. The game itself answers what is asked under /api/ (game.rs).
use crate::{Settings, game::{Line, Order, Question}, site::{Site, hex, is_pack, kind}};
use axum::{
    body::{Body, Bytes, to_bytes},
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header as h},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, atomic::{AtomicU32, AtomicUsize, Ordering}, mpsc::Sender},
    time::Instant,
};
use tokio::sync::{mpsc::unbounded_channel, oneshot};

/// Characters in a world somebody brings along, twice over: as text in JSON it is longer
const BIG: usize = 16_000_000;
const PAGES: usize = 200;
const PLAIN: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const YEAR: &str = "Max-Age=31536000";

pub struct Server {
    pub settings: Settings,
    pub site: Arc<Site>,
    pub game: Sender<Order>,
    pub pass: String,
    pub open: Arc<AtomicUsize>,
    pub next: AtomicU32,
    /// guesses at the word, and when they were last counted down: guessing goes at one a second, for everybody together
    pub tries: Mutex<(f64, Instant)>,
}

fn say(status: u16, kind: &'static str, text: impl Into<Body>) -> Response {
    (StatusCode::from_u16(status).unwrap(), [(h::CONTENT_TYPE, kind)], text.into()).into_response()
}
fn no(status: u16, why: &'static str) -> Response {
    say(status, PLAIN, why)
}
pub fn hash(t: &str) -> String {
    hex(&Sha256::digest(t))
}
/// Takes as long whether the first letter is wrong or the last
fn same(a: &str, b: &str) -> bool {
    Sha256::digest(a).iter().zip(Sha256::digest(b)).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}
fn header<'a>(m: &'a HeaderMap, k: h::HeaderName) -> &'a str {
    m.get(k).and_then(|v| v.to_str().ok()).unwrap_or("")
}
fn cookie<'a>(m: &'a HeaderMap, name: &str) -> Option<&'a str> {
    m.get_all(h::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
}
fn without_port(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((n, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => name,
    }
}

pub async fn serve(State(s): State<Arc<Server>>, ConnectInfo(at): ConnectInfo<SocketAddr>, r: Request) -> Response {
    let mut new = None;
    let mut out = answer(&s, at.ip(), r, &mut new).await;
    let m = out.headers_mut();
    m.insert(h::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    m.insert(h::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    m.insert(h::CONTENT_SECURITY_POLICY, HeaderValue::from_static("frame-ancestors 'self'"));
    m.entry(h::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    if let Some(secret) = new {
        m.append(h::SET_COOKIE, s.bake("saltpine-me", &secret));
    }
    out
}

impl Server {
    fn bake(&self, name: &str, value: &str) -> HeaderValue {
        let safe = if self.settings.proxy { "; Secure" } else { "" };
        HeaderValue::from_str(&format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; {YEAR}{safe}")).unwrap()
    }
    fn door(&self, wrong: bool) -> Response {
        let ask = if wrong { "That is not the word. Try again" } else { "This server asks for its word" };
        say(401, HTML, format!(r#"<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width"><title>Saltpine Isles</title><style>body{{font:18px system-ui;background:#17414f;color:#f3ead2;display:grid;place-items:center;min-height:90vh}}form{{display:grid;gap:12px;max-width:20em}}input,button{{font:inherit;padding:8px}}</style><form method=post action="/enter"><b>Saltpine Isles</b><label for=w>{ask}</label><input id=w name=word type=password autofocus required><button>Enter</button></form>"#))
    }
    /// Counts guesses down, then says whether another is allowed
    fn may_guess(&self) -> bool {
        let mut t = self.tries.lock().unwrap();
        t.0 = (t.0 - t.1.elapsed().as_secs_f64()).max(0.);
        t.1 = Instant::now();
        t.0 < 20.
    }
}

/// new: a secret for a browser that has none yet, or its own again, so that it does not run out
async fn answer(s: &Arc<Server>, at: IpAddr, r: Request, new: &mut Option<String>) -> Response {
    let set = &s.settings;
    let (head, body) = r.into_parts();
    let m = &head.headers;
    let mut from = at.to_canonical().to_string();
    if set.proxy {
        let l = m.get_all("x-forwarded-for").iter().next_back().and_then(|v| v.to_str().ok()).unwrap_or("");
        if let Some(last) = l.split(',').map(str::trim).rfind(|x| !x.is_empty()) {
            from = last.to_owned();
        }
    }
    let name = header(m, h::HOST).to_ascii_lowercase();
    if !set.hosts.contains(without_port(&name)) {
        return no(403, "This server does not go by that name. Whoever runs it can add it to HOSTS.");
    }
    if !set.from.is_empty() {
        let ip = from.parse::<IpAddr>().map(|ip| ip.to_canonical());
        if !ip.is_ok_and(|ip| ip == IpAddr::from([127, 0, 0, 1]) || ip == IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1]) || set.from.iter().any(|n| n.contains(&ip))) {
            return no(403, "This server is not open to your network.");
        }
    }
    let p = head.uri.path();
    let post = head.method == Method::POST;
    // no page of the game asks for a way up
    if p.split('/').any(|x| matches!(x.to_ascii_lowercase().replace("%2e", ".").as_str(), "." | "..")) {
        return no(404, "Missing");
    }
    if p == "/api/hello" {
        return say(200, "application/json", serde_json::json!({"saltpine": s.site.build}).to_string());
    }
    // orders come from this server's own pages, never from another site a player has open
    if post {
        let o = url::Url::parse(header(m, h::ORIGIN)).ok().and_then(|u| Some(match u.port() {
            Some(p) => format!("{}:{p}", u.host_str()?),
            None => u.host_str()?.to_owned(),
        }));
        if o.as_deref() != Some(&name) {
            return no(403, "Orders are taken from the game’s own page only");
        }
    }
    if !set.word.is_empty() {
        if p == "/enter" && post {
            let Ok(b) = to_bytes(body, 1000).await else { return no(413, "That is too much at once") };
            if !s.may_guess() {
                return no(429, "Too many tries. Wait a little.");
            }
            let word = form_urlencoded::parse(&b).find(|(k, _)| k == "word").map(|(_, v)| v.into_owned()).unwrap_or_default();
            if !same(&word, &set.word) {
                s.tries.lock().unwrap().0 += 1.;
                return s.door(true);
            }
            return (StatusCode::SEE_OTHER, [(h::LOCATION, HeaderValue::from_static("/")), (h::SET_COOKIE, s.bake("saltpine", &s.pass))]).into_response();
        }
        if !cookie(m, "saltpine").is_some_and(|c| same(c, &s.pass)) {
            return if p.starts_with("/api/") { no(401, "This server asks for its word") } else { s.door(false) };
        }
    }
    if let Some(what) = p.strip_prefix("/api/") {
        // who is asking: a secret only this browser knows. The game gets a hash of it, and so do its files
        let secret = cookie(m, "saltpine-me").filter(|c| c.len() == 64 && c.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_owned).unwrap_or_else(|| fresh(new));
        let me = hash(&secret);
        if what == "events" && head.method == Method::GET {
            let walk = form_urlencoded::parse(head.uri.query().unwrap_or("").as_bytes()).find(|(k, _)| k == "walk").map(|(_, v)| v.into_owned()).unwrap_or_default();
            return events(s, from, me, walk);
        }
        let method = match head.method {
            Method::GET => "GET",
            Method::POST => "POST",
            _ => return no(404, "Missing"),
        };
        let Ok(b) = to_bytes(body, if what == "world" { BIG } else { 65536 }).await else { return no(413, "That is too much at once") };
        let (reply, hear) = oneshot::channel();
        let q = Question { method, path: what.to_owned(), body: String::from_utf8_lossy(&b).into_owned(), me };
        if s.game.send(Order::Ask(q, reply)).is_err() {
            return no(503, "The game is closing");
        }
        let Ok(a) = hear.await else { return no(503, "The game is closing") };
        let mut out = Response::new(Body::from(a.body));
        *out.status_mut() = StatusCode::from_u16(a.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let kind = if a.kind == "text/plain" { PLAIN } else { &a.kind };
        if !kind.is_empty() && let Ok(v) = HeaderValue::from_str(kind) {
            out.headers_mut().insert(h::CONTENT_TYPE, v);
        }
        return out;
    }
    if head.method != Method::GET && head.method != Method::HEAD {
        return no(404, "Missing");
    }
    let empty = head.method == Method::HEAD;
    if let Some((pack, file)) = p.strip_prefix("/packs/").and_then(|x| x.split_once('/')) {
        return if s.site.packs.iter().any(|x| x == pack) && is_pack_file(file) { pack_file(s, m, pack, file, empty).await } else { no(404, "Missing") };
    }
    let pages = &s.site.pages;
    let page = if p.ends_with('/') { pages.get(&format!("{p}index.html")) } else { pages.get(p) }.or_else(|| pages.get(&format!("{p}.html")));
    let Some(page) = page else {
        let art = format!("/art{p}.html");
        if pages.contains_key(&art) && let Ok(to) = HeaderValue::from_str(&art) {
            return (StatusCode::FOUND, [(h::LOCATION, to)]).into_response();
        }
        return no(404, "Missing");
    };
    if page.kind == HTML {
        match cookie(m, "saltpine-me").filter(|c| c.len() == 64 && c.bytes().all(|b| b.is_ascii_hexdigit())) {
            Some(c) => *new = Some(c.to_owned()),
            None => { fresh(new); }
        }
    }
    let mut out = Response::new(Body::empty());
    let z = page.zipped.as_ref().filter(|_| header(m, h::ACCEPT_ENCODING).split(',').any(|e| e.split(';').next().unwrap().trim() == "gzip"));
    let o = out.headers_mut();
    o.insert(h::CACHE_CONTROL, HeaderValue::from_static("no-cache")); // asked about each time, sent only when changed
    o.insert(h::ETAG, HeaderValue::from_str(&page.tag).unwrap());
    o.insert(h::VARY, HeaderValue::from_static("Accept-Encoding"));
    if header(m, h::IF_NONE_MATCH) == page.tag {
        *out.status_mut() = StatusCode::NOT_MODIFIED;
        return out;
    }
    if z.is_some() {
        o.insert(h::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    let data = z.unwrap_or(&page.plain).clone();
    o.insert(h::CONTENT_TYPE, HeaderValue::from_static(page.kind));
    o.insert(h::CONTENT_LENGTH, data.len().into());
    if !empty {
        *out.body_mut() = Body::from(data);
    }
    out
}
fn fresh(new: &mut Option<String>) -> String {
    let mut b = [0; 32];
    getrandom::fill(&mut b).expect("chance");
    new.insert(hex(&b)).clone()
}

/// One open page: whatever the game says to it, until either lets go
fn events(s: &Arc<Server>, from: String, me: String, walk: String) -> Response {
    struct Leaving(Arc<Server>, u32);
    impl Drop for Leaving {
        fn drop(&mut self) {
            self.0.open.fetch_sub(1, Ordering::Relaxed);
            let _ = self.0.game.send(Order::Leave(self.1));
        }
    }
    if s.open.fetch_add(1, Ordering::Relaxed) >= PAGES {
        s.open.fetch_sub(1, Ordering::Relaxed);
        return no(503, "This server is full");
    }
    let id = s.next.fetch_add(1, Ordering::Relaxed);
    let (to, hear) = unbounded_channel::<String>();
    let waiting = Arc::new(AtomicUsize::new(0));
    let _ = s.game.send(Order::Enter { id, from, me, walk, line: Line { to, waiting: waiting.clone() } });
    let words = stream::unfold((hear, Leaving(s.clone(), id)), move |(mut hear, leaving)| {
        let waiting = waiting.clone();
        async move {
            let m = hear.recv().await?;
            waiting.fetch_sub(m.len(), Ordering::Relaxed);
            Some((Bytes::from(m), (hear, leaving)))
        }
    });
    let mut out = say(200, "text/event-stream", Body::from_stream(words.map(Ok::<_, std::convert::Infallible>)));
    out.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    out
}

/// folders and one file of small letters, digits and dashes
fn is_pack_file(f: &str) -> bool {
    let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    f.rsplit_once('.').is_some_and(|(n, end)| matches!(end, "png" | "webp" | "json") && n.split('/').all(word))
}
async fn pack_file(s: &Server, m: &HeaderMap, pack: &str, file: &str, empty: bool) -> Response {
    debug_assert!(is_pack(pack));
    let path = s.settings.packs.join(pack).join(file);
    let Ok(about) = tokio::fs::metadata(&path).await else { return no(404, "Missing") };
    if !about.is_file() {
        return no(404, "Missing");
    }
    let when = about.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default().as_millis();
    let tag = format!("\"{when}-{}\"", about.len());
    let mut out = if header(m, h::IF_NONE_MATCH) == tag {
        StatusCode::NOT_MODIFIED.into_response()
    } else if empty {
        say(200, kind(file).unwrap(), Body::empty())
    } else {
        let Ok(d) = tokio::fs::read(&path).await else { return no(404, "Missing") };
        say(200, kind(file).unwrap(), d)
    };
    out.headers_mut().insert(h::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    out.headers_mut().insert(h::ETAG, HeaderValue::from_str(&tag).unwrap());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        for (n, w) in [("localhost:8742", "localhost"), ("[::1]:80", "[::1]"), ("[::1]", "[::1]"), ("a.b", "a.b"), ("a:", "a:")] {
            assert_eq!(without_port(n), w);
        }
        assert!(is_pack_file("art/a-1.webp") && is_pack_file("pack.json"));
        for bad in ["../a.json", "a/../b.png", ".json", "a//b.png", "A.png", "a.txt", "%2e%2e/a.json"] {
            assert!(!is_pack_file(bad), "{bad}");
        }
        assert!(same("a", "a") && !same("a", "b") && !same("", "a"));
    }
}
