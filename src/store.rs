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
    time::{Duration, UNIX_EPOCH},
};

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
        let tray = Arc::new((Mutex::new(Tray::default()), Condvar::new()));
        let (t, r) = (tray.clone(), root.to_owned());
        let clerk = std::thread::spawn(move || clerk(&r, &t));
        Ok(Self { root: root.to_owned(), tray, clerk: Some(clerk) })
    }
    /// Everything there is, as JSON: [[name, text, when], …]
    pub fn entries(&self) -> String {
        let mut out = vec![];
        read(&self.root, "", &mut out);
        serde_json::to_string(&out).expect("plain texts")
    }
    pub fn keep(&self, name: String, what: Option<String>) -> Result<(), String> {
        if !is_name(&name) {
            return Err(format!("Not a name for a file: {name}"));
        }
        self.tray.0.lock().unwrap().late.insert(name, what);
        self.tray.1.notify_one();
        Ok(())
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
fn read(root: &Path, dir: &str, out: &mut Vec<(String, String, f64)>) {
    let Ok(l) = fs::read_dir(root.join(dir)) else { return };
    for e in l.flatten() {
        let Ok(file) = e.file_name().into_string() else { continue };
        let name = format!("{dir}{file}");
        if e.path().is_dir() {
            read(root, &format!("{name}/"), out)
        } else if let Some(n) = name.strip_suffix(".json").filter(|n| is_name(n)) {
            let when = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
            match fs::read_to_string(e.path()) {
                Ok(text) => out.push((n.to_owned(), text, when.as_secs_f64() * 1e3)),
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
        out.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(out.iter().map(|e| (e.0.as_str(), e.1.as_str())).collect::<Vec<_>>(), [("saves/one", "49"), ("two", "{}")]);
        fs::remove_dir_all(root).unwrap();
    }
}
