//! The game's files, read once: whoever plays gets the version that runs here, whatever happens to the folder.
use crate::hex;
use hmac_sha256::Hash;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    sync::Arc,
};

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
    pub plain: Arc<[u8]>,
    /// The same, made small when the image was built (Dockerfile): a file beside it that ends in .gz
    pub zipped: Option<Arc<[u8]>>,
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
        } else if kind(name.strip_suffix(".gz").unwrap_or(&name)).is_some() {
            out.insert(name, fs::read(e.path())?);
        }
    }
    Ok(())
}
/// Names that need no care when they are written into a script
pub fn is_word(d: &str) -> bool {
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn words(l: impl Iterator<Item = String>) -> String {
    format!("[{}]", l.map(|w| format!("\"{w}\"")).collect::<Vec<_>>().join(","))
}
impl Site {
    pub fn read(root: &Path, packs: &Path, art: bool, offer: &[String]) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        walk(root, "", &mut files).map_err(|e| format!("The game is not in {}: {e}. Put it there first: node engine/tools/join.mjs site art", root.display()))?;
        let art = art && files.contains_key("art/js/kit.mjs"); // without the art part it is the base game alone
        if !art {
            files.retain(|f, _| !f.starts_with("art/"));
        }
        let mut small: BTreeMap<String, Vec<u8>> = files.extract_if(.., |f, _| f.ends_with(".gz")).map(|(f, d)| (f[..f.len() - 3].to_owned(), d)).collect();
        small.remove("js/config.mjs"); // it is about to change
        let mut names: Vec<String> = fs::read_dir(packs).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok())
            .filter(|d| is_word(d) && packs.join(d).join("pack.json").exists()).collect();
        names.sort();
        if let Some(w) = offer.iter().find(|w| !is_word(w)) {
            return Err(format!("OFFER: {w} is nothing the game has"));
        }
        let (packs, offer) = (words(names.iter().map(|p| p.to_owned())), words(offer.iter().cloned()));
        let mut sum = Hash::new();
        for (f, d) in &files {
            sum.update(f);
            sum.update(d);
        }
        sum.update(&packs);
        sum.update(&offer);
        let build = hex(&sum.finalize())[..10].to_owned();
        let sources = files.iter().filter(|(f, _)| f.ends_with(".mjs")).filter_map(|(f, d)| Some((f.clone(), String::from_utf8(d.clone()).ok()?))).collect();

        // the copy handed out plays here and not alone in the browser
        let conf = files.get_mut("js/config.mjs").ok_or("The game has no config.mjs")?;
        let mut t = String::from_utf8_lossy(conf).into_owned();
        for (k, v) in [
            ("server", "\"api/\"".into()),
            ("art", if art { "\"art/js/\"" } else { "null" }.into()),
            ("packs", words(names.iter().map(|p| format!("packs/{p}")))),
            ("offer", offer),
            ("build", format!("\"{build}\"")),
        ] {
            let start = format!("export const {k}=");
            let from = if t.starts_with(&start) { 0 } else { t.find(&format!("\n{start}")).ok_or(format!("config.mjs has no {k}"))? + 1 };
            let to = t[from..].find('\n').map_or(t.len(), |n| from + n);
            t.replace_range(from..to, &format!("{start}{v}"));
        }
        *conf = t.into_bytes();

        let pages = files.into_iter().map(|(f, d)| {
            let tag = format!("\"{}\"", &hex(&Hash::hash(&d))[..16]);
            (format!("/{f}"), Page { zipped: small.remove(&f).map(Into::into), kind: kind(&f).unwrap(), tag, plain: d.into() })
        }).collect();
        Ok(Self { pages, packs: names, build, art, sources })
    }
    /// A file of the game as it came, for the game itself
    pub fn source(&self, path: &str) -> Option<String> {
        self.sources.get(path).cloned()
    }
}
