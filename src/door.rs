//! The word one enters once, and the pass one gets for it.
use crate::{chance, hex};
use hmac_sha256::{HMAC, Hash};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Mutex, MutexGuard},
    time::Instant,
};

/// Wrong words one address may try at once, and how long until it may try one more
const GUESSES: f64 = 10.;
const AGAIN: f64 = 30.;
/// Addresses remembered at most
const MANY: usize = 20_000;
/// People from one address, and in all, who may be about to enter the word at one moment
const HERE: usize = 4;
const ALL: usize = 32;

pub struct Door {
    word: String,
    pass: String,
    seen: Mutex<HashMap<u128, Guest>>,
}
struct Guest {
    wrong: f64,
    at: Instant,
    inside: usize,
}
impl Guest {
    fn left(&self) -> f64 {
        (self.wrong - self.at.elapsed().as_secs_f64() / AGAIN).max(0.)
    }
}
#[derive(PartialEq, Debug)]
pub enum Said {
    Right,
    Wrong,
    TooOften,
}

/// Takes as long whether the first letter is wrong or the last
pub fn same(a: &str, b: &str) -> bool {
    Hash::hash(a.as_bytes()).iter().zip(Hash::hash(b.as_bytes())).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}
/// One home, one entry: whoever has an IPv6 address has 2⁶⁴ of them
fn home(a: Option<IpAddr>) -> u128 {
    match a.map(|a| a.to_canonical()) {
        Some(IpAddr::V4(a)) => a.to_bits().into(),
        Some(IpAddr::V6(a)) => a.to_bits() >> 64 << 64,
        None => 1,
    }
}

impl Door {
    /// The pass is a number out of the hat, kept in `file` so that nobody has to enter the word again after a restart. It says
    /// nothing about the word, and is thrown away when the word changes.
    pub fn new(word: String, file: &Path) -> Self {
        let sign = |pass: &str| hex(&HMAC::mac(&word, pass));
        let old = fs::read_to_string(file).unwrap_or_default();
        let kept = old.trim().split_once(' ').filter(|(p, s)| is_secret(p) && same(s, &sign(p))).map(|(p, _)| p.to_owned());
        let pass = kept.unwrap_or_else(|| {
            let p = hex(&chance::<32>());
            let write = || {
                let _ = fs::remove_file(file);
                fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?.write_all(format!("{p} {}\n", sign(&p)).as_bytes())
            };
            if !word.is_empty() && let Err(e) = write() {
                println!("Could not keep {}: {e}. After a restart everybody enters the word again", file.display());
            }
            p
        });
        Self { word, pass, seen: Mutex::default() }
    }
    /// Without a word there is no door at all
    pub fn open(&self) -> bool {
        self.word.is_empty()
    }
    pub fn lets_in(&self, pass: Option<&str>) -> bool {
        self.open() || pass.is_some_and(|p| same(p, &self.pass))
    }
    pub fn pass(&self) -> &str {
        &self.pass
    }
    fn guests(&self) -> MutexGuard<'_, HashMap<u128, Guest>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Somebody at this address is about to say the word: whether there is room to listen. `f` hears them out
    pub fn hear(&self, from: Option<IpAddr>, f: impl FnOnce() -> Option<String>) -> Option<Said> {
        let home = home(from);
        {
            let mut g = self.guests();
            if g.len() >= MANY {
                g.retain(|_, g| g.inside > 0 || g.left() > 0.);
                if g.len() >= MANY {
                    g.retain(|_, g| g.inside > 0);
                }
            }
            let all: usize = if g.len() < ALL { ALL - 1 } else { g.values().map(|g| g.inside).sum() };
            let me = g.entry(home).or_insert(Guest { wrong: 0., at: Instant::now(), inside: 0 });
            if me.left() > GUESSES - 1. {
                return Some(Said::TooOften);
            }
            if me.inside >= HERE || all >= ALL {
                return Some(Said::TooOften);
            }
            me.inside += 1;
        }
        let word = f();
        let right = word.as_ref().is_some_and(|w| same(w, &self.word));
        let mut g = self.guests();
        let me = g.get_mut(&home)?;
        me.inside -= 1;
        // several at once count as well
        if word.is_some() && me.left() > GUESSES - 1. {
            return Some(Said::TooOften);
        }
        if !right {
            (me.wrong, me.at) = (me.left() + 1., Instant::now());
        }
        word.map(|_| if right { Said::Right } else { Said::Wrong })
    }
}
pub fn is_secret(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stranger_locks_out_only_himself() {
        let d = Door::new("periwinkle".into(), Path::new("/nowhere/at/all"));
        let (a, b) = (Some("10.0.0.1".parse().unwrap()), Some("10.0.0.2".parse().unwrap()));
        let say = |who, w: &str| d.hear(who, || Some(w.to_owned())).unwrap();
        for _ in 0..10 {
            assert_eq!(say(a, "no"), Said::Wrong);
        }
        assert_eq!(say(a, "periwinkle"), Said::TooOften);
        assert_eq!(say(b, "periwinkle"), Said::Right);
        // the same house in IPv6, another address of it
        let (c, e, f) = (Some("2001:db8::1".parse().unwrap()), Some("2001:db8::ffff:2".parse().unwrap()), Some("2001:db8:0:1::1".parse().unwrap()));
        for _ in 0..10 {
            say(c, "no");
        }
        assert_eq!(say(e, "periwinkle"), Said::TooOften);
        assert_eq!(say(f, "periwinkle"), Said::Right);
        // what was never said counts as a try, and nobody stays inside
        assert_eq!(d.hear(b, || None), None);
        assert!(d.guests().values().all(|g| g.inside == 0));
    }
    #[test]
    fn many_strangers_take_no_room() {
        let d = Door::new("w".into(), Path::new("/nowhere/at/all"));
        for k in 0..60_000u32 {
            d.hear(Some(IpAddr::V4(k.into())), || Some("no".into()));
        }
        assert!(d.guests().len() <= MANY);
    }
    #[test]
    fn the_pass_lasts_until_the_word_changes() {
        let f = std::env::temp_dir().join(format!("saltpine-door-{}", std::process::id()));
        let _ = fs::remove_file(&f);
        let (a, b, c) = (Door::new("one".into(), &f), Door::new("one".into(), &f), Door::new("two".into(), &f));
        assert_eq!(a.pass, b.pass);
        assert_ne!(b.pass, c.pass);
        assert!(!fs::read_to_string(&f).unwrap().contains("two"));
        assert!(a.lets_in(Some(b.pass())) && !c.lets_in(Some(b.pass())) && !c.lets_in(None) && !c.lets_in(Some("")));
        fs::remove_file(f).unwrap();
    }
}
