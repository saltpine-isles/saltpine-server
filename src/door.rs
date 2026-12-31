//! The two words one may enter, the players' and the admins', and the passes one gets for them.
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

/// A word and the pass that stands for it
struct Key {
    word: String,
    pass: String,
}
pub struct Door {
    player: Key,
    admin: Key,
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
/// What somebody may do. Where no word is asked at all, everybody may do everything
#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Role {
    Anybody,
    Player,
    Admin,
}
impl Role {
    /// As the game calls it (host.mjs)
    pub fn name(self) -> &'static str {
        match self {
            Role::Anybody => "",
            Role::Player => "player",
            Role::Admin => "admin",
        }
    }
}
#[derive(PartialEq, Debug)]
pub enum Said {
    Right(Role),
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

impl Key {
    /// The pass is a number out of the hat, kept in `file` so that nobody has to enter the word again after a restart. It says
    /// nothing about the word, and is thrown away when the word changes.
    fn new(word: String, file: &Path) -> Self {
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
        Self { word, pass }
    }
    /// A word that was never set opens nothing
    fn opens(&self, word: &str) -> bool {
        !self.word.is_empty() && same(word, &self.word)
    }
    fn is_pass(&self, pass: Option<&str>) -> bool {
        !self.word.is_empty() && pass.is_some_and(|p| same(p, &self.pass))
    }
}
impl Door {
    pub fn new(word: String, admin: String, folder: &Path) -> Self {
        Self { player: Key::new(word, &folder.join("door.key")), admin: Key::new(admin, &folder.join("admin.key")), seen: Mutex::default() }
    }
    /// Without any word there is no door at all
    pub fn open(&self) -> bool {
        self.player.word.is_empty() && self.admin.word.is_empty()
    }
    /// Who somebody is by the passes they carry; None: they have to give the word first
    pub fn role(&self, player: Option<&str>, admin: Option<&str>) -> Option<Role> {
        if self.open() {
            Some(Role::Anybody)
        } else if self.admin.is_pass(admin) {
            Some(Role::Admin)
        } else {
            (self.player.word.is_empty() || self.player.is_pass(player)).then_some(Role::Player)
        }
    }
    pub fn pass(&self, role: Role) -> &str {
        if role == Role::Admin { &self.admin.pass } else { &self.player.pass }
    }
    fn guests(&self) -> MutexGuard<'_, HashMap<u128, Guest>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Somebody at this address is about to say the word: whether there is room to listen. `f` hears them out. `admin`: only
    /// the admins' word will do
    pub fn hear(&self, from: Option<IpAddr>, admin: bool, f: impl FnOnce() -> Option<String>) -> Option<Said> {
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
        let right = word.as_ref().and_then(|w| if self.admin.opens(w) { Some(Role::Admin) } else { (!admin && self.player.opens(w)).then_some(Role::Player) });
        let mut g = self.guests();
        let me = g.get_mut(&home)?;
        me.inside -= 1;
        // several at once count as well
        if word.is_some() && me.left() > GUESSES - 1. {
            return Some(Said::TooOften);
        }
        if right.is_none() {
            (me.wrong, me.at) = (me.left() + 1., Instant::now());
        }
        word.map(|_| right.map_or(Said::Wrong, Said::Right))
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
        let d = Door::new("periwinkle".into(), "honeysuckle".into(), Path::new("/nowhere/at/all"));
        let (a, b) = (Some("10.0.0.1".parse().unwrap()), Some("10.0.0.2".parse().unwrap()));
        let say = |who, w: &str| d.hear(who, false, || Some(w.to_owned())).unwrap();
        for _ in 0..10 {
            assert_eq!(say(a, "no"), Said::Wrong);
        }
        assert_eq!(say(a, "periwinkle"), Said::TooOften);
        assert_eq!(say(b, "periwinkle"), Said::Right(Role::Player));
        // the same house in IPv6, another address of it
        let (c, e, f) = (Some("2001:db8::1".parse().unwrap()), Some("2001:db8::ffff:2".parse().unwrap()), Some("2001:db8:0:1::1".parse().unwrap()));
        for _ in 0..10 {
            say(c, "no");
        }
        assert_eq!(say(e, "periwinkle"), Said::TooOften);
        assert_eq!(say(f, "periwinkle"), Said::Right(Role::Player));
        // what was never said counts as a try, and nobody stays inside
        assert_eq!(d.hear(b, false, || None), None);
        assert!(d.guests().values().all(|g| g.inside == 0));
    }
    #[test]
    fn many_strangers_take_no_room() {
        let d = Door::new("w".into(), String::new(), Path::new("/nowhere/at/all"));
        for k in 0..60_000u32 {
            d.hear(Some(IpAddr::V4(k.into())), false, || Some("no".into()));
        }
        assert!(d.guests().len() <= MANY);
    }
    #[test]
    fn a_pass_lasts_until_its_word_changes() {
        let f = std::env::temp_dir().join(format!("saltpine-door-{}", std::process::id()));
        let _ = fs::remove_dir_all(&f);
        fs::create_dir_all(&f).unwrap();
        let door = |w: &str, a: &str| Door::new(w.into(), a.into(), &f);
        let a = door("one", "boss");
        let (p, q) = (a.pass(Role::Player).to_owned(), a.pass(Role::Admin).to_owned());
        assert_ne!(p, q);
        let b = door("one", "boss");
        assert_eq!((b.role(Some(&p), None), b.role(None, Some(&q)), b.role(Some(&p), Some(&q))), (Some(Role::Player), Some(Role::Admin), Some(Role::Admin)));
        // neither pass does for the other, and nothing does for none
        assert_eq!((b.role(Some(&q), None), b.role(None, Some(&p)), b.role(Some(&p), Some(&p)), b.role(None, None), b.role(Some(""), Some(""))), (None, None, Some(Role::Player), None, None));
        let c = door("two", "boss");
        assert_eq!((c.role(Some(&p), None), c.role(None, Some(&q))), (None, Some(Role::Admin)), "each by itself");
        assert!(!fs::read_to_string(f.join("door.key")).unwrap().contains("two"));
        assert_eq!(door("two", "chief").role(None, Some(&q)), None);
        fs::remove_dir_all(f).unwrap();
    }
    #[test]
    fn who_is_who() {
        let door = |w: &str, a: &str| Door::new(w.into(), a.into(), Path::new("/nowhere/at/all"));
        let say = |d: &Door, w: &str, admin| d.hear(None, admin, || Some(w.to_owned())).unwrap();
        let d = door("one", "boss");
        assert_eq!((say(&d, "one", false), say(&d, "boss", false), say(&d, "one", true), say(&d, "boss", true)), (Said::Right(Role::Player), Said::Right(Role::Admin), Said::Wrong, Said::Right(Role::Admin)));
        // no admins' word: nobody is one, not even with nothing
        let d = door("one", "");
        assert_eq!((say(&d, "", false), say(&d, "", true), d.role(None, Some(d.pass(Role::Admin)))), (Said::Wrong, Said::Wrong, None));
        // no players' word: everybody is a player
        let d = door("", "boss");
        assert_eq!((d.role(None, None), say(&d, "", false), say(&d, "boss", true)), (Some(Role::Player), Said::Wrong, Said::Right(Role::Admin)));
        assert_eq!(door("", "").role(None, None), Some(Role::Anybody));
    }
}
