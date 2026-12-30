//! The game's files, read once: whoever plays gets the version that runs here, whatever happens to the folder.
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, HashMap}, fs, io::Write, path::Path};

pub fn kind(path: &str) -> Option<&'static str> {
    Some(match path.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "mjs" => "text/javascript",
        "webp" => "image/webp",
        "png" => "image/png",
        "ogg" => "audio/ogg",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => return None,
    })
}
pub struct Page {
    pub plain: axum::body::Bytes,
    pub zipped: Option<axum::body::Bytes>,
    pub kind: &'static str,
    pub tag: String,
}
pub struct Site {
    pub pages: HashMap<String, Page>,
    pub packs: Vec<String>,
    pub build: String,
    pub art: bool,
    sources: HashMap<String, String>,
}
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
fn walk(root: &Path, dir: &str, out: &mut BTreeMap<String, Vec<u8>>) -> std::io::Result<()> {
    for e in fs::read_dir(root.join(dir))? {
        let e = e?;
        let Ok(file) = e.file_name().into_string() else { continue };
        if file.starts_with('.') {
            continue;
        }
        let name = format!("{dir}{file}");
        if e.path().is_dir() {
            walk(root, &format!("{name}/"), out)?
        } else if kind(&name).is_some() {
            out.insert(name, fs::read(e.path())?);
        }
    }
    Ok(())
}
impl Site {
    pub fn read(root: &Path, packs: &Path, art: bool, offer: &[String]) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        walk(root, "", &mut files).map_err(|e| format!("The game is not in {}: {e}. Put it there first: node engine/tools/join.mjs site art", root.display()))?;
        let art = art && files.contains_key("art/js/kit.mjs"); // without the art part it is the base game alone
        if !art {
            files.retain(|f, _| !f.starts_with("art/"));
        }
        let mut names: Vec<String> = fs::read_dir(packs).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok())
            .filter(|d| is_pack(d) && packs.join(d).join("pack.json").exists()).collect();
        names.sort();
        let mut sum = Sha256::new();
        for (f, d) in &files {
            sum.update(f);
            sum.update(d);
        }
        sum.update(serde_json::json!([names, offer]).to_string());
        let build = hex(&sum.finalize())[..10].to_owned();
        let sources = files.iter().filter(|(f, _)| f.ends_with(".mjs")).filter_map(|(f, d)| Some((f.clone(), String::from_utf8(d.clone()).ok()?))).collect();

        // the copy handed out plays here and not alone in the browser
        let conf = files.get_mut("js/config.mjs").ok_or("The game has no config.mjs")?;
        let mut t = String::from_utf8_lossy(conf).into_owned();
        for (k, v) in [
            ("server", serde_json::json!("api/")),
            ("art", if art { serde_json::json!("art/js/") } else { serde_json::Value::Null }),
            ("packs", names.iter().map(|p| format!("packs/{p}")).collect()),
            ("offer", offer.iter().cloned().collect()),
            ("build", serde_json::json!(build)),
        ] {
            let start = format!("export const {k}=");
            let from = if t.starts_with(&start) { 0 } else { t.find(&format!("\n{start}")).ok_or(format!("config.mjs has no {k}"))? + 1 };
            let to = t[from..].find('\n').map_or(t.len(), |n| from + n);
            t.replace_range(from..to, &format!("{start}{v}"));
        }
        *conf = t.into_bytes();

        let pages = files.into_iter().map(|(f, d)| {
            let tag = format!("\"{}\"", &hex(&Sha256::digest(&d))[..16]);
            let zipped = matches!(f.rsplit_once('.').unwrap().1, "html" | "mjs" | "json" | "svg").then(|| {
                let mut z = GzEncoder::new(vec![], Compression::default());
                z.write_all(&d).unwrap();
                z.finish().unwrap().into()
            });
            (format!("/{f}"), Page { zipped, kind: kind(&f).unwrap(), tag, plain: d.into() })
        }).collect();
        Ok(Self { pages, packs: names, build, art, sources })
    }
    /// A file of the game as it came, for the game itself
    pub fn source(&self, path: &str) -> Option<String> {
        self.sources.get(path).cloned()
    }
}
pub fn is_pack(d: &str) -> bool {
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
