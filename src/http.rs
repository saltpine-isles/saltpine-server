//! Who may come in, and what they get. Before the password there are four answers and nothing else: the page that asks for it,
//! whether it was right, that somebody is not let in, and that the server is alive. None of them touches the game, a file or
//! more than a few hundred bytes of what was sent.
use crate::{
    Settings, chance,
    door::{Door, Role, Said, is_secret},
    game::{Line, Order, Question},
    hex,
    site::{Site, kind},
    wire::{Body, End, Request, Response, Wire, field},
};
use hmac_sha256::Hash;
use std::{
    fs,
    net::{IpAddr, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
        mpsc::{Sender, channel},
    },
    time::Duration,
};

/// Characters in a world somebody brings along, twice over: as text in JSON it is longer
const BIG: usize = 16_000_000;
const PAGES: usize = 200;
/// Connections of those who have not shown a pass: from the first number on they are hurried, from the second on turned away
const CROWD: usize = 100;
const FULL: usize = 400;
const FRIENDS: usize = 800;
const PLAIN: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'";
const SHUT: &str = "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub struct Server {
    pub settings: Settings,
    pub site: Arc<Site>,
    pub door: Door,
    pub game: Sender<Order>,
    pub pages: AtomicUsize,
    pub next: AtomicU32,
    pub guests: AtomicUsize,
    pub friends: AtomicUsize,
}
enum Out {
    Say(Response),
    /// an open page: whatever the game says to it, until either lets go
    Listen(Request, String, String, Role),
}
impl From<Response> for Out {
    fn from(r: Response) -> Self {
        Out::Say(r)
    }
}

fn no(status: u16, why: &str) -> Response {
    Response::new(status, PLAIN, Body::Text(why.to_owned()))
}
fn trouble(e: End) -> Result<Response, End> {
    match e {
        End::Bad(s) => Ok(no(s, if s == 413 { "That is too much at once" } else { "That was not understood" })),
        End::Gone => Err(End::Gone),
    }
}
fn without_port(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((n, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => name,
    }
}
/// Counts a connection among the guests or the friends for as long as it lasts
struct Counted<'a>(&'a Server, bool);
impl Counted<'_> {
    fn on(s: &Server, friend: bool) -> &AtomicUsize {
        if friend { &s.friends } else { &s.guests }
    }
    fn set(&mut self, friend: bool) {
        if friend != self.1 {
            Self::on(self.0, self.1).fetch_sub(1, Relaxed);
            self.1 = friend;
            Self::on(self.0, friend).fetch_add(1, Relaxed);
        }
    }
}
impl Drop for Counted<'_> {
    fn drop(&mut self) {
        Self::on(self.0, self.1).fetch_sub(1, Relaxed);
    }
}

/// Whether another connection fits
pub fn room(s: &Server) -> bool {
    s.guests.load(Relaxed) < FULL && s.friends.load(Relaxed) < FRIENDS
}
/// One connection, from its first byte to its last
pub fn serve(s: &Server, stream: TcpStream) {
    let Ok(at) = stream.peer_addr() else { return };
    let Ok(mut wire) = Wire::new(stream) else { return };
    s.guests.fetch_add(1, Relaxed);
    let mut who = Counted(s, false);
    loop {
        let (friend, crowded) = (who.1, || s.guests.load(Relaxed) > CROWD);
        let rest = || Duration::from_secs(if friend { 75 } else if crowded() { 1 } else { 15 });
        let r = match wire.next(rest, Duration::from_secs(if !friend && crowded() { 2 } else { 10 })) {
            Ok(r) => r,
            Err(e) => {
                if let Ok(a) = trouble(e) {
                    let _ = wire.answer(s.dress(a), false, true);
                }
                return;
            }
        };
        let short = r.method == "HEAD";
        let role = s.door.role(r.cookie(s.jar("saltpine")), r.cookie(s.jar("saltpine-admin")));
        let known = role.is_some();
        who.set(known);
        let out = s.answer(&mut wire, r, at.ip(), role);
        match out {
            Ok(Out::Say(a)) => {
                if wire.answer(s.dress(a), short, !known && crowded()).is_err() {
                    return;
                }
            }
            Ok(Out::Listen(r, from, me, role)) => {
                let _ = s.listen(&mut wire, r, from, me, role);
                return;
            }
            Err(e) => {
                if let Ok(a) = trouble(e) {
                    let _ = wire.answer(s.dress(a), false, true);
                }
                return;
            }
        }
    }
}

impl Server {
    /// Over https a cookie's name can say that no neighbour under the same domain may set it
    fn jar(&self, name: &'static str) -> &'static str {
        match (self.settings.proxy, name) {
            (true, "saltpine") => "__Host-saltpine",
            (true, "saltpine-admin") => "__Host-saltpine-admin",
            (true, _) => "__Host-saltpine-me",
            (false, n) => n,
        }
    }
    /// An admin is one for half a day, since others may use the same browser; all else lasts a year
    fn bake(&self, name: &'static str, value: &str) -> String {
        format!("{}={value}; Path=/; HttpOnly; SameSite={}{}", self.jar(name), if name == "saltpine-admin" { "Strict; Max-Age=43200" } else { "Lax; Max-Age=31536000" }, if self.settings.proxy { "; Secure" } else { "" })
    }
    /// What every answer wears
    fn dress(&self, mut r: Response) -> Response {
        let has = |r: &Response, k| r.headers.iter().any(|h| h.0 == k);
        if !has(&r, "Content-Security-Policy") {
            r = r.with("Content-Security-Policy", POLICY);
        }
        if !has(&r, "Cache-Control") {
            r = r.with("Cache-Control", "no-store");
        }
        if self.settings.proxy {
            r = r.with("Strict-Transport-Security", "max-age=31536000");
        }
        r.with("X-Content-Type-Options", "nosniff").with("Referrer-Policy", "same-origin").with("Cross-Origin-Opener-Policy", "same-origin").with("Cross-Origin-Resource-Policy", "same-origin")
    }
    /// `title`: what is behind this door. `to`: where they were going, and land once they are in
    fn door_page(&self, status: u16, ask: &str, title: &str, to: &str) -> Response {
        let title = title.replace('&', "&amp;").replace('<', "&lt;");
        let to: String = if to == "/" { String::new() } else { to.bytes().fold("?to=".into(), |o, b| if b.is_ascii_alphanumeric() { o + &(b as char).to_string() } else { format!("{o}%{b:02X}") }) };
        Response::new(status, HTML, Body::Text(format!(r#"<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width"><title>{title}</title><style>body{{font:18px system-ui;background:#17414f;color:#f3ead2;display:grid;place-items:center;min-height:90vh}}form{{display:grid;gap:12px;max-width:20em}}input,button{{font:inherit;padding:8px}}</style><form method=post action="/enter{to}"><b>{title}</b><label for=w>{ask}</label><input id=w name=word type=password autofocus required><button>Enter</button></form>"#)))
            .with("Content-Security-Policy", SHUT)
    }
    /// Where somebody comes from: with a proxy in front, what it says, and it adds to the end of the list
    fn from(&self, r: &Request, at: IpAddr) -> Option<IpAddr> {
        let from = if self.settings.proxy { r.last_header("x-forwarded-for").and_then(|l| l.rsplit(',').map(str::trim).find(|x| !x.is_empty())) } else { None };
        from.map_or(Some(at), |f| f.parse().ok()).map(|a: IpAddr| a.to_canonical())
    }

    fn answer(&self, wire: &mut Wire, r: Request, at: IpAddr, role: Option<Role>) -> Result<Out, End> {
        let set = &self.settings;
        let name = r.header("host").unwrap_or("").to_ascii_lowercase();
        // another program of this proxy's, which asks here whether somebody may come in (forward_auth in Caddy)
        let beside = set.beside.get(without_port(&name));
        if beside.is_none() && !set.hosts.contains(without_port(&name)) {
            return Ok(no(403, "This server does not go by that name. Whoever runs it can add it to HOSTS.").into());
        }
        let from = self.from(&r, at);
        if !set.from.is_empty() && !from.is_some_and(|a| a.is_loopback() || set.from.iter().any(|n| n.holds(a))) {
            return Ok(no(403, "This server is not open to your network.").into());
        }
        let post = match r.method.as_str() {
            "GET" | "HEAD" => false,
            "POST" => true,
            _ => return Ok(no(404, "Missing").into()),
        };
        if r.path == "/api/hello" && beside.is_none() {
            return Ok(Response::new(200, "application/json", Body::Text("{\"saltpine\":true}".into())).into());
        }
        let title = beside.map_or("Saltpine Isles", |t| t);
        // orders come from this server's own pages, never from another site a player has open
        if post {
            let o = r.header("origin").unwrap_or("");
            if o.strip_prefix("https://").or(o.strip_prefix("http://")).is_none_or(|o| !o.eq_ignore_ascii_case(&name)) {
                return Ok(no(403, "Orders are taken from the game’s own page only").into());
            }
        }
        if r.path == "/enter" && post && !self.door.open() {
            // the game's own page asks for the admins' word and says so (link.mjs); at the door either will do
            let to = r.asks("to");
            let to = to.as_deref().filter(|t| beside.is_some() && is_way(t)).unwrap_or("/");
            let said = self.door.hear(from, r.asks("as").as_deref() == Some("admin"), || field(&wire.body(500, Duration::from_secs(5)).ok()?, "word"));
            return Ok(match said {
                Some(Said::Right(role)) => {
                    let mut out = Response::new(303, PLAIN, Body::None).with("Location", to).with("Set-Cookie", self.bake("saltpine", self.door.pass(Role::Player)));
                    if role == Role::Admin {
                        out = out.with("Set-Cookie", self.bake("saltpine-admin", self.door.pass(Role::Admin)));
                    }
                    out
                }
                Some(Said::Wrong) => self.door_page(401, "That is not the word. Try again", title, to),
                Some(Said::TooOften) => self.door_page(429, "Too many tries. Wait half a minute and try again", title, to),
                None => self.door_page(400, "This server asks for its word", title, to),
            }.into());
        }
        let Some(role) = role else {
            // what they asked the program beside for, as the proxy tells it
            let to = beside.and_then(|_| r.last_header("x-forwarded-uri")).filter(|t| is_way(t)).unwrap_or("/");
            return Ok(if r.path.starts_with("/api/") || to.starts_with("/api/") { no(401, "This server asks for its word") } else { self.door_page(401, "This server asks for its word", title, to) }.into());
        };
        if beside.is_some() {
            return Ok(Response::new(204, PLAIN, Body::None).into());
        }
        // --- from here on it is somebody with the word --------------------------------------------------------------------
        self.inside(wire, r, from, post, role)
    }

    fn inside(&self, wire: &mut Wire, r: Request, from: Option<IpAddr>, post: bool, role: Role) -> Result<Out, End> {
        // no page of the game asks for a way up
        if r.path.split('/').any(|x| matches!(x.to_ascii_lowercase().replace("%2e", ".").as_str(), "." | "..")) {
            return Ok(no(404, "Missing").into());
        }
        let mine = r.cookie(self.jar("saltpine-me")).filter(|c| is_secret(c)).map(str::to_owned);
        if let Some(what) = r.path.strip_prefix("/api/") {
            // who is asking: a secret only this browser knows. The game gets a hash of it, and so do its files
            let (secret, new) = mine.map_or_else(|| (hex(&chance::<32>()), true), |m| (m, false));
            let me = hex(&Hash::hash(secret.as_bytes()));
            if what == "events" && !post {
                return Ok(Out::Listen(r, from.map_or("?".into(), |f| f.to_string()), me, role));
            }
            let (most, time) = if what == "world" && role != Role::Player { (BIG, 120) } else { (65536, 20) };
            let body = String::from_utf8_lossy(&wire.body(most, Duration::from_secs(time))?).into_owned();
            let (reply, hear) = channel();
            let q = Question { method: if post { "POST" } else { "GET" }, path: what.to_owned(), body, me, role: role.name() };
            let Some(a) = self.game.send(Order::Ask(q, reply)).ok().and_then(|()| hear.recv().ok()) else { return Ok(no(503, "The game is closing").into()) };
            let mut out = Response { status: a.status, headers: vec![], body: Body::Text(a.body) };
            if !a.kind.is_empty() {
                out = out.with("Content-Type", if a.kind == "text/plain" { PLAIN } else { &a.kind });
            }
            return Ok(if new { out.with("Set-Cookie", self.bake("saltpine-me", &secret)) } else { out }.into());
        }
        if post {
            return Ok(no(404, "Missing").into());
        }
        if let Some((pack, file)) = r.path.strip_prefix("/packs/").and_then(|x| x.split_once('/')) {
            return Ok(if self.site.packs.iter().any(|x| x == pack) && is_pack_file(file) { self.pack_file(&r, pack, file) } else { no(404, "Missing") }.into());
        }
        let (pages, p) = (&self.site.pages, &r.path);
        let page = if p.ends_with('/') { pages.get(&format!("{p}index.html")) } else { pages.get(p) }.or_else(|| pages.get(&format!("{p}.html")));
        let Some(page) = page else {
            let art = format!("/art{p}.html");
            return Ok(if pages.contains_key(&art) { Response::new(302, PLAIN, Body::None).with("Location", art) } else { no(404, "Missing") }.into());
        };
        // asked about each time, sent only when changed
        let mut out = Response::new(200, page.kind, Body::None).with("Cache-Control", "no-cache").with("ETag", &*page.tag).with("Vary", "Accept-Encoding");
        if page.kind == HTML {
            // a secret for a browser that has none yet, or its own again, so that it does not run out
            out = out.with("Set-Cookie", self.bake("saltpine-me", &mine.unwrap_or_else(|| hex(&chance::<32>()))));
        }
        if r.header("if-none-match") == Some(&page.tag) {
            out.status = 304;
            return Ok(out.into());
        }
        let small = r.header("accept-encoding").unwrap_or("").split(',').any(|e| e.split(';').next().unwrap_or("").trim() == "gzip");
        out.body = Body::Bytes(match &page.zipped {
            Some(z) if small => {
                out = out.with("Content-Encoding", "gzip");
                z.clone()
            }
            _ => page.plain.clone(),
        });
        Ok(out.into())
    }

    fn listen(&self, wire: &mut Wire, r: Request, from: String, me: String, role: Role) -> Result<(), End> {
        struct Leaving<'a>(&'a Server, u32);
        impl Drop for Leaving<'_> {
            fn drop(&mut self) {
                self.0.pages.fetch_sub(1, Relaxed);
                let _ = self.0.game.send(Order::Leave(self.1));
            }
        }
        let id = self.next.fetch_add(1, Relaxed);
        if self.pages.fetch_add(1, Relaxed) >= PAGES {
            self.pages.fetch_sub(1, Relaxed);
            return wire.answer(self.dress(no(503, "This server is full")), false, true);
        }
        let (to, hear) = channel::<Arc<str>>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let _ = self.game.send(Order::Enter { id, from, me, role: role.name(), walk: r.asks("walk").unwrap_or_default(), line: Line { to, waiting: waiting.clone() } });
        let _leaving = Leaving(self, id);
        wire.begin(self.dress(Response::new(200, "text/event-stream", Body::None).with("X-Accel-Buffering", "no")))?;
        while let Ok(m) = hear.recv() {
            wire.send(m.as_bytes(), Duration::from_secs(30))?;
            waiting.fetch_sub(m.len(), Relaxed);
        }
        Ok(())
    }

    fn pack_file(&self, r: &Request, pack: &str, file: &str) -> Response {
        let path = self.settings.packs.join(pack).join(file);
        let Some(about) = fs::metadata(&path).ok().filter(|m| m.is_file()) else { return no(404, "Missing") };
        let when = about.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default().as_millis();
        let tag = format!("\"{when}-{}\"", about.len());
        let out = Response::new(304, kind(file).unwrap_or(PLAIN), Body::None).with("Cache-Control", "no-cache").with("ETag", &*tag);
        if r.header("if-none-match") == Some(&tag) {
            return out;
        }
        match fs::read(&path) {
            Ok(d) => Response { status: 200, body: Body::Bytes(d.into()), ..out },
            Err(_) => no(404, "Missing"),
        }
    }
}
/// A page of the same place and nothing else: no other website, no tricks with it, and not the door itself
fn is_way(t: &str) -> bool {
    t.len() <= 200 && t.starts_with('/') && !t.starts_with("//") && !t.starts_with("/enter") && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"/?=&._-".contains(&b))
}
/// folders and one file of small letters, digits and dashes
fn is_pack_file(f: &str) -> bool {
    let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    f.rsplit_once('.').is_some_and(|(n, end)| matches!(end, "png" | "webp" | "json") && n.split('/').all(word))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        for (n, w) in [("localhost:8742", "localhost"), ("[::1]:80", "[::1]"), ("[::1]", "[::1]"), ("a.b", "a.b"), ("a:", "a:")] {
            assert_eq!(without_port(n), w);
        }
        assert!(is_way("/") && is_way("/?room=ours&x=1"));
        for bad in ["", "//a.b", "/\\a.b", "https://a.b", "a", "/a b", "/\r\nX: y", "/\"><script>", "/%2f", "/enter"] {
            assert!(!is_way(bad), "{bad}");
        }
        assert!(is_pack_file("art/a-1.webp") && is_pack_file("pack.json"));
        for bad in ["../a.json", "a/../b.png", ".json", "a//b.png", "A.png", "a.txt", "%2e%2e/a.json"] {
            assert!(!is_pack_file(bad), "{bad}");
        }
    }
}
