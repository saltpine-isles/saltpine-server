//! HTTP/1.1, as little of it as the game needs, over plain threads. What comes in may be from anybody: every wait has an end,
//! every size a limit, and whatever is not plainly right is refused.
use std::{
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

const HEAD: usize = 16 << 10;
const LINES: usize = 64;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    headers: Vec<(String, String)>,
    size: Size,
    last: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Size {
    Known(usize),
    Chunks,
}
pub enum Body {
    None,
    Text(String),
    Bytes(Arc<[u8]>),
}
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Body,
}
impl Response {
    pub fn new(status: u16, kind: &str, body: Body) -> Self {
        Self { status, headers: vec![("Content-Type", kind.to_owned())], body }
    }
    pub fn with(mut self, k: &'static str, v: impl Into<String>) -> Self {
        self.headers.push((k, v.into()));
        self
    }
}
/// Why nothing more comes over this line
#[derive(Debug, PartialEq)]
pub enum End {
    /// It is over, and there is nobody to tell
    Gone,
    /// What came is refused with this status
    Bad(u16),
}
impl From<std::io::Error> for End {
    fn from(_: std::io::Error) -> Self {
        End::Gone
    }
}

impl Request {
    /// The one header of that name. Two of a kind never get this far where it matters (parse)
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0 == name).map(|h| h.1.as_str())
    }
    pub fn last_header(&self, name: &str) -> Option<&str> {
        self.headers.iter().rfind(|h| h.0 == name).map(|h| h.1.as_str())
    }
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.headers.iter().filter(|h| h.0 == "cookie").flat_map(|h| h.1.split(';')).find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
    }
    pub fn asks(&self, name: &str) -> Option<String> {
        field(self.query.as_bytes(), name)
    }
}
/// One field of a form or of what stands behind the ? in an address
pub fn field(form: &[u8], name: &str) -> Option<String> {
    let part = form.split(|b| *b == b'&').find_map(|p| p.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
    let hex = |b: Option<&u8>| b.and_then(|b| (*b as char).to_digit(16));
    let (mut out, mut k) = (vec![], 0);
    while k < part.len() {
        match (part[k], hex(part.get(k + 1)), hex(part.get(k + 2))) {
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                k += 2
            }
            (b'+', ..) => out.push(b' '),
            (b, ..) => out.push(b),
        }
        k += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// The head of a request, and how long it is; None when there is more to come
fn parse(b: &[u8]) -> Result<Option<(Request, usize)>, End> {
    let mut lines = [httparse::EMPTY_HEADER; LINES];
    let mut r = httparse::Request::new(&mut lines);
    let n = match r.parse(b) {
        Ok(httparse::Status::Complete(n)) => n,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(httparse::Error::TooManyHeaders) => return Err(End::Bad(431)),
        Err(_) => return Err(End::Bad(400)),
    };
    let (method, target) = (r.method.unwrap_or("").to_owned(), r.path.unwrap_or(""));
    if r.version != Some(1) || !target.starts_with('/') {
        return Err(End::Bad(400));
    }
    let mut headers = vec![];
    for h in r.headers.iter() {
        // a player's name is never in a header: all that is more than ASCII is refused
        let v = std::str::from_utf8(h.value).ok().filter(|v| v.is_ascii()).ok_or(End::Bad(400))?;
        headers.push((h.name.to_ascii_lowercase(), v.trim().to_owned()));
    }
    let all = |n: &str| headers.iter().filter(|h| h.0 == n).map(|h| h.1.as_str()).collect::<Vec<_>>();
    // where two could be read in two ways, a proxy and this server might not agree
    if all("host").len() != 1 || all("origin").len() > 1 {
        return Err(End::Bad(400));
    }
    let size = match (&all("content-length")[..], &all("transfer-encoding")[..]) {
        ([], []) => Size::Known(0),
        ([n], []) if !n.is_empty() && n.len() < 12 && n.bytes().all(|b| b.is_ascii_digit()) => Size::Known(n.parse().map_err(|_| End::Bad(400))?),
        ([], [t]) if t.eq_ignore_ascii_case("chunked") => Size::Chunks,
        _ => return Err(End::Bad(400)),
    };
    let last = all("connection").iter().any(|c| c.split(',').any(|c| c.trim().eq_ignore_ascii_case("close")));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (path, query) = (path.to_owned(), query.to_owned());
    Ok(Some((Request { method, path, query, headers, size, last }, n)))
}

/// One connection. `got`: what has come and is not used yet
pub struct Wire {
    to: TcpStream,
    got: Vec<u8>,
    /// a body that was not fetched: nothing after it can be trusted
    owed: Option<(Size, bool)>,
    last: bool,
}
impl Wire {
    pub fn new(to: TcpStream) -> std::io::Result<Self> {
        to.set_nodelay(true)?;
        to.set_write_timeout(Some(Duration::from_secs(10)))?;
        Ok(Self { to, got: vec![], owed: None, last: false })
    }
    /// Takes in what comes, until `end`
    fn more(&mut self, end: Instant) -> Result<(), End> {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(End::Bad(408));
        }
        self.to.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        let mut b = [0; 16 << 10];
        match self.to.read(&mut b) {
            Ok(0) => Err(End::Gone),
            Ok(n) => {
                self.got.extend_from_slice(&b[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Err(End::Bad(408)),
            Err(_) => Err(End::Gone),
        }
    }
    /// The next request. `rest`: how long the line may be quiet before it begins, asked again every second; once begun, its
    /// head has `head` to arrive
    pub fn next(&mut self, rest: impl Fn() -> Duration, head: Duration) -> Result<Request, End> {
        if self.last || self.owed.is_some() {
            return Err(End::Gone);
        }
        let start = Instant::now();
        while self.got.is_empty() {
            if start.elapsed() >= rest() {
                return Err(End::Gone);
            }
            match self.more(Instant::now() + Duration::from_secs(1)) {
                Ok(()) | Err(End::Bad(408)) => {}
                Err(e) => return Err(e),
            }
        }
        let end = Instant::now() + head;
        loop {
            if let Some((r, n)) = parse(&self.got)? {
                if n > HEAD {
                    return Err(End::Bad(431));
                }
                self.got.drain(..n);
                self.last = r.last;
                self.owed = (r.size != Size::Known(0)).then(|| (r.size, r.header("expect").is_some()));
                return Ok(r);
            }
            if self.got.len() > HEAD {
                return Err(End::Bad(431));
            }
            self.more(end)?;
        }
    }
    /// What came with the request, when it is no more than `most` and here within `time`
    pub fn body(&mut self, most: usize, time: Duration) -> Result<Vec<u8>, End> {
        let Some((size, asks)) = self.owed else { return Ok(vec![]) };
        if matches!(size, Size::Known(n) if n > most) {
            return Err(End::Bad(413));
        }
        if asks {
            self.to.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        let end = Instant::now() + time;
        let out = match size {
            Size::Known(n) => self.take(n, end)?,
            Size::Chunks => {
                let mut out = vec![];
                loop {
                    let line = self.line(end)?;
                    let n = std::str::from_utf8(&line).ok().filter(|t| (1..=8).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|t| usize::from_str_radix(t, 16).ok()).ok_or(End::Bad(400))?;
                    if n > most - out.len() {
                        return Err(End::Bad(413));
                    }
                    if n > 0 {
                        out.append(&mut self.take(n, end)?);
                    }
                    // an empty line ends each piece, and the last, empty one as well; more headers there are refused
                    if !self.line(end)?.is_empty() {
                        return Err(End::Bad(400));
                    }
                    if n == 0 {
                        break out;
                    }
                }
            }
        };
        self.owed = None;
        Ok(out)
    }
    fn take(&mut self, n: usize, end: Instant) -> Result<Vec<u8>, End> {
        while self.got.len() < n {
            self.more(end)?;
        }
        let rest = self.got.split_off(n);
        Ok(std::mem::replace(&mut self.got, rest))
    }
    fn line(&mut self, end: Instant) -> Result<Vec<u8>, End> {
        loop {
            if let Some(n) = self.got.windows(2).position(|w| w == b"\r\n") {
                let l = self.take(n, end)?;
                self.got.drain(..2);
                return Ok(l);
            }
            if self.got.len() > 32 {
                return Err(End::Bad(400));
            }
            self.more(end)?;
        }
    }
    /// `short`: only the head, for HEAD. `close`: this was the last one
    pub fn answer(&mut self, r: Response, short: bool, close: bool) -> Result<(), End> {
        self.last |= close || self.owed.is_some();
        let body: &[u8] = match &r.body {
            Body::None => &[],
            Body::Text(t) => t.as_bytes(),
            Body::Bytes(b) => b,
        };
        let mut head = self.head(&r);
        if r.status != 304 && r.status != 204 {
            head += &format!("Content-Length: {}\r\n", body.len());
        }
        if self.last {
            head += "Connection: close\r\n";
        }
        head += "\r\n";
        let mut out = head.into_bytes();
        if !short {
            out.extend_from_slice(body);
        }
        self.send(&out, Duration::from_secs(if out.len() > 1 << 20 { 120 } else { 30 }))?;
        if self.last {
            self.hang_up();
        }
        Ok(())
    }
    /// The head of an answer that goes on until somebody hangs up
    pub fn begin(&mut self, r: Response) -> Result<(), End> {
        self.last = true;
        let head = self.head(&r) + "Connection: close\r\n\r\n";
        self.send(head.as_bytes(), Duration::from_secs(10))
    }
    /// The whole of it within `time`, however slowly the other side takes it
    pub fn send(&mut self, mut b: &[u8], time: Duration) -> Result<(), End> {
        let end = Instant::now() + time;
        while !b.is_empty() {
            match self.to.write(&b[..b.len().min(64 << 10)]) {
                Ok(0) => return Err(End::Gone),
                Ok(n) => b = &b[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(End::Gone),
            }
            if Instant::now() > end {
                return Err(End::Gone);
            }
        }
        Ok(())
    }
    fn head(&self, r: &Response) -> String {
        let mut h = format!("HTTP/1.1 {} {}\r\n", r.status, reason(r.status));
        for (k, v) in &r.headers {
            // nothing that comes from outside can end a line here
            let v: String = v.chars().filter(|c| !c.is_control()).collect();
            h += &format!("{k}: {v}\r\n");
        }
        h
    }
    /// Lets the other side read the last answer before the line is cut, even when it is still talking
    fn hang_up(&mut self) {
        if self.owed.is_none() {
            return;
        }
        let _ = self.to.shutdown(Shutdown::Write);
        let end = Instant::now() + Duration::from_secs(1);
        let mut left = 1 << 20;
        while left > 0 && self.more(end).is_ok() {
            left -= self.got.len().min(left);
            self.got.clear();
        }
    }
}
fn reason(s: u16) -> &'static str {
    match s {
        200 => "OK",
        204 => "No Content",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Answer",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    fn bad(t: &str) -> Option<u16> {
        match parse(t.as_bytes()) {
            Err(End::Bad(n)) => Some(n),
            _ => None,
        }
    }
    #[test]
    fn heads() {
        let (r, n) = parse(b"GET /a?walk=w1&b=%41+c HTTP/1.1\r\nHost: x\r\nCookie: a=1; b=2\r\nCookie: c=3\r\nX-Forwarded-For: 1\r\nX-Forwarded-For: 2, 3\r\n\r\nrest").ok().flatten().unwrap();
        assert_eq!((r.path.as_str(), r.asks("walk").unwrap().as_str(), r.asks("b").unwrap().as_str(), r.asks("c")), ("/a", "w1", "A c", None));
        assert_eq!((r.cookie("a"), r.cookie("b"), r.cookie("c"), r.cookie("d"), r.last_header("x-forwarded-for")), (Some("1"), Some("2"), Some("3"), None, Some("2, 3")));
        assert_eq!(n, 118);
        assert!(parse(b"GET / HTTP/1.1\r\nHost: x\r\n").unwrap().is_none());
        for t in [
            "GET / HTTP/1.0\r\nHost: x\r\n\r\n",
            "GET http://x/ HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET * HTTP/1.1\r\nHost: x\r\n\r\n",
            "GET / HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: x\r\nHost: y\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nOrigin: a\r\nOrigin: b\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: +1\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: -1\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1,1\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 99999999999999\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding : chunked\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: x\r\nA: b\r\n folded\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: \u{e9}\r\n\r\n",
        ] {
            assert_eq!(bad(t), Some(400), "{t:?}");
        }
        assert_eq!(bad(&format!("GET / HTTP/1.1\r\nHost: x\r\n{}\r\n", "A: b\r\n".repeat(70))), Some(431));
    }
    #[test]
    fn noise() {
        // no bytes, in whatever order, bring it down
        let mut x = 88172645463325252u64;
        let mut dice = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let good = b"POST /api/act?walk=%4 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nCookie: a=b;c\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        for _ in 0..300_000 {
            let mut b = good.to_vec();
            for _ in 0..1 + dice() % 6 {
                let at = dice() as usize % b.len();
                match dice() % 4 {
                    0 => b[at] = dice() as u8,
                    1 => b.truncate(at.max(1)),
                    2 => b.insert(at, dice() as u8),
                    _ => {
                        b.remove(at);
                        b.push(b'\n')
                    }
                }
            }
            if let Ok(Some((r, n))) = parse(&b) {
                assert!(n <= b.len());
                let _ = (r.cookie("a"), r.asks("walk"), field(&b, "walk"));
            }
        }
    }
    fn pair() -> (TcpStream, Wire) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (c, Wire::new(l.accept().unwrap().0).unwrap())
    }
    const S: Duration = Duration::from_millis(300);
    #[test]
    fn bodies() {
        let read = |t: &str, most| {
            let (mut c, mut w) = pair();
            c.write_all(t.as_bytes()).unwrap();
            w.next(|| S, S)?;
            w.body(most, S)
        };
        let chunks = |t: &str| format!("POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n{t}");
        assert_eq!(read("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello", 5).unwrap(), b"hello");
        assert_eq!(read("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 6\r\n\r\nhello!", 5), Err(End::Bad(413)));
        assert_eq!(read("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 6\r\n\r\nhello", 9), Err(End::Bad(408)));
        assert_eq!(read(&chunks("5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n"), 6).unwrap(), b"hello!");
        assert_eq!(read(&chunks("5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n"), 5), Err(End::Bad(413)));
        assert_eq!(read(&chunks("ffffffff\r\n"), 5), Err(End::Bad(413)));
        for t in ["5;a=b\r\nhello\r\n0\r\n\r\n", "+5\r\nhello\r\n", "5\r\nhelloo\r\n", "\r\n\r\n", "123456789\r\n", "0\r\nA: b\r\n\r\n", &"1".repeat(40)] {
            assert_eq!(read(&chunks(t), 99), Err(End::Bad(400)), "{t:?}");
        }
    }
    #[test]
    fn slowly() {
        // one byte at a time does not buy more time
        let (mut c, mut w) = pair();
        let t = std::thread::spawn(move || {
            for b in b"GET / HTTP/1.1\r\nHost: x\r\nA: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" {
                if c.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let a = Instant::now();
        assert_eq!(w.next(|| S, S).err(), Some(End::Bad(408)));
        assert!(a.elapsed() < Duration::from_millis(600));
        drop(w);
        t.join().unwrap();
        // two requests at once are answered one after the other; what follows a body nobody fetched is not
        let (mut c, mut w) = pair();
        c.write_all(b"GET /1 HTTP/1.1\r\nHost: x\r\n\r\nPOST /2 HTTP/1.1\r\nHost: x\r\nContent-Length: 30\r\n\r\nGET /3 HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        assert_eq!(w.next(|| S, S).unwrap().path, "/1");
        assert_eq!(w.next(|| S, S).unwrap().path, "/2");
        w.answer(Response::new(200, "a", Body::None), false, false).unwrap();
        assert_eq!(w.next(|| S, S).err(), Some(End::Gone));
    }
}
