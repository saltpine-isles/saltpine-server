//! The host's filing cabinet (js/host/store.mjs of the engine) in a folder: 'saves/first-light' is saves/first-light.json there.
//! Every file is written beside itself and then renamed, so a power cut leaves the old one or the new one, never half.
//! Writing happens on a thread of its own, so a slow disk does not hold up the game; of several versions waiting, only the
//! last is written.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// One file: its name without .json, what is in it, and when it was written, in milliseconds
pub struct Entry {
    pub name: String,
    pub text: String,
    pub when: f64,
}
type Late = BTreeMap<String, Option<String>>;
#[derive(Default)]
struct Tray {
    late: Late,
    closing: bool,
}
pub struct Cabinet {
    root: PathBuf,
    tray: Arc<(Mutex<Tray>, Condvar)>,
    clerk: Option<JoinHandle<()>>,
}

/// small letters, digits and dashes, in folders of the same
fn is_name(n: &str) -> bool {
    n.split('/').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
}
fn put(root: &Path, name: &str, what: Option<&str>) -> std::io::Result<()> {
    let to = root.join(format!("{name}.json"));
    let Some(text) = what else {
        return fs::remove_file(to).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    };
    fs::create_dir_all(to.parent().unwrap())?;
    let beside = root.join(format!("{name}.json.tmp"));
    let mut f = File::create(&beside)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(beside, to)
}

impl Cabinet {
    pub fn open(root: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(root)?;
        recover(root);
        let tray = Arc::new((Mutex::new(Tray::default()), Condvar::new()));
        let (t, r) = (tray.clone(), root.to_owned());
        let clerk = std::thread::spawn(move || clerk(&r, &t));
        Ok(Self { root: root.to_owned(), tray, clerk: Some(clerk) })
    }
    /// Everything there is
    pub fn entries(&self) -> Vec<Entry> {
        let mut out = vec![];
        read(&self.root, "", &mut out);
        out
    }
    pub fn keep(&self, name: String, what: Option<String>) -> Result<(), String> {
        if !is_name(&name) {
            return Err(format!("Not a name for a file: {name}"));
        }
        self.tray.0.lock().unwrap().late.insert(name, what);
        self.tray.1.notify_one();
        Ok(())
    }
    /// The game broke. Notes when, for `recover`
    pub fn tripped(&mut self) {
        let mut l = trips(&self.root);
        l.push(now());
        let _ = fs::write(self.root.join(TRIPS), l.iter().map(|t| format!("{t}\n")).collect::<String>());
    }
    /// Waits until all is written that can be
    pub fn finish(&mut self) {
        self.tray.0.lock().unwrap().closing = true;
        self.tray.1.notify_one();
        if let Some(c) = self.clerk.take() {
            let _ = c.join();
        }
    }
}
const TRIPS: &str = "tripped";
const SOON: u64 = 10 * 60;
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
fn trips(root: &Path) -> Vec<u64> {
    let t = fs::read_to_string(root.join(TRIPS)).unwrap_or_default();
    t.lines().filter_map(|l| l.parse().ok()).filter(|t| now().saturating_sub(*t) < SOON).collect()
}
/// A world the game breaks on would break it again at every start, and nobody could get in to load another. After the third
/// time within ten minutes it is set aside among the autosaves, and the newest of those takes its place; if that one breaks
/// it too, the next. When there is none left the game begins a new world, as on the first day.
fn recover(root: &Path) {
    if trips(root).len() < 3 {
        return;
    }
    let _ = fs::remove_file(root.join(TRIPS));
    let mut l = vec![];
    read(root, "autosave/", &mut l);
    let hour = (now().saturating_sub(3600) * 1000) as f64;
    let aside = l.iter().filter(|e| e.name.starts_with("autosave/set-aside-") && e.when > hour).count();
    l.retain(|e| !e.name.starts_with("autosave/set-aside-"));
    l.sort_by(|a, b| b.when.total_cmp(&a.when));
    let _ = fs::create_dir_all(root.join("autosave"));
    let to = format!("autosave/set-aside-{}", now());
    if let Ok(t) = fs::read_to_string(root.join("world.json")) {
        let _ = put(root, &to, Some(&t));
    }
    let next = l.get(aside);
    println!("The game broke three times on the world being played. It is kept as {to}; {}", next.map_or("a new one begins".into(), |e| format!("{} is played instead", e.name)));
    if let Err(e) = put(root, "world", next.map(|e| e.text.as_str())) {
        println!("Could not change worlds: {e}");
    }
}
fn read(root: &Path, dir: &str, out: &mut Vec<Entry>) {
    let Ok(l) = fs::read_dir(root.join(dir)) else { return };
    for e in l.flatten() {
        let Ok(file) = e.file_name().into_string() else { continue };
        let name = format!("{dir}{file}");
        if e.path().is_dir() {
            read(root, &format!("{name}/"), out)
        } else if let Some(n) = name.strip_suffix(".json").filter(|n| is_name(n)) {
            let when = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
            match fs::read_to_string(e.path()) {
                Ok(text) => out.push(Entry { name: n.to_owned(), text, when: when.as_secs_f64() * 1e3 }),
                Err(x) => println!("Could not read {name}: {x}"),
            }
        }
    }
}
/// A full disk must not stop the game: what could not be written is tried again
fn clerk(root: &Path, (tray, bell): &(Mutex<Tray>, Condvar)) {
    let mut troubled = false;
    loop {
        let (now, closing) = {
            let mut t = tray.lock().unwrap();
            if troubled && !t.closing {
                t = bell.wait_timeout_while(t, Duration::from_secs(10), |t| !t.closing).unwrap().0;
            }
            t = bell.wait_while(t, |t| t.late.is_empty() && !t.closing).unwrap();
            (std::mem::take(&mut t.late), t.closing)
        };
        let mut failed = Late::new();
        for (name, what) in now {
            if let Err(e) = put(root, &name, what.as_deref()) {
                if !troubled || closing {
                    println!("Could not keep {name}: {e}");
                }
                failed.insert(name, what);
            }
        }
        troubled = !failed.is_empty();
        let mut t = tray.lock().unwrap();
        for (name, what) in failed {
            t.late.entry(name).or_insert(what);
        }
        if closing {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_and_finds() {
        for bad in ["", "../x", "a/../b", "/a", "a/", "A", "a.b", "a\\b"] {
            assert!(!is_name(bad), "{bad}");
        }
        let root = std::env::temp_dir().join(format!("saltpine-cabinet-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut c = Cabinet::open(&root).unwrap();
        for k in 0..50 {
            c.keep("saves/one".into(), Some(k.to_string())).unwrap();
        }
        c.keep("two".into(), Some("{}".into())).unwrap();
        c.keep("gone".into(), Some("{}".into())).unwrap();
        c.keep("gone".into(), None).unwrap();
        assert!(c.keep("../out".into(), None).is_err());
        c.finish();
        let mut out = vec![];
        read(&root, "", &mut out);
        out.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(out.iter().map(|e| (e.name.as_str(), e.text.as_str())).collect::<Vec<_>>(), [("saves/one", "49"), ("two", "{}")]);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_world_that_breaks_the_game_is_set_aside() {
        let root = std::env::temp_dir().join(format!("saltpine-trips-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let world = |r: &Path| fs::read_to_string(r.join("world.json")).ok();
        let trip = |n| {
            for _ in 0..n {
                let mut c = Cabinet::open(&root).unwrap();
                c.finish();
                c.tripped();
            }
            Cabinet::open(&root).unwrap().finish();
        };
        put(&root, "autosave/old", Some("old")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        put(&root, "autosave/new", Some("new")).unwrap();
        put(&root, "world", Some("bad")).unwrap();
        trip(2);
        assert_eq!(world(&root).unwrap(), "bad", "twice may be chance");
        trip(1);
        assert_eq!(world(&root).unwrap(), "new");
        std::thread::sleep(Duration::from_millis(1100));
        trip(3);
        assert_eq!(world(&root).unwrap(), "old");
        std::thread::sleep(Duration::from_millis(1100));
        trip(3);
        assert_eq!(world(&root), None, "none left");
        let mut l = vec![];
        read(&root, "autosave/", &mut l);
        assert_eq!(l.len(), 5, "nothing is lost");
        fs::remove_dir_all(root).unwrap();
    }
}
