//! 1Password's extension for Chrome, which can talk to the 1Password app
//! (the Safari one only reaches it through Safari). It is taken from another
//! browser on this Mac, which installed it and keeps it up to date. Dim runs
//! its own copy, with what WebKit lacks filled in by ext-shim.js.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const ID: &str = "aeblfdkhhhdcdjpifhhbdiojplfjncoa";
const SHIM: &str = include_str!("../resources/ext-shim.js");
/// The copy's folder. Its name also names the extension's storage.
pub const FOLDER: &str = "1password-app";
const BROWSERS: [(&str, &str); 6] = [
    ("Google/Chrome", "Chrome"),
    ("Arc/User Data", "Arc"),
    ("BraveSoftware/Brave-Browser", "Brave"),
    ("Microsoft Edge", "Edge"),
    ("Vivaldi", "Vivaldi"),
    ("Chromium", "Chromium"),
];

#[derive(Clone)]
pub struct Source {
    pub browser: &'static str,
    pub path: PathBuf,
    version: Vec<u32>,
}

fn id() -> String {
    std::env::var("DIM_TEST_BRIDGE_ID").ok().filter(|_| std::env::var_os("DIM_TEST").is_some()).unwrap_or_else(|| ID.into())
}

fn root() -> Option<PathBuf> {
    if std::env::var_os("DIM_TEST").is_some() {
        return std::env::var_os("DIM_TEST_BROWSERS").map(PathBuf::from);
    }
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support"))
}

fn version(name: &str) -> Vec<u32> {
    name.split(['.', '_']).map(|n| n.parse().unwrap_or(0)).collect()
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

fn manifest(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).ok()?).ok()
}

/// The newest copy another browser has.
pub fn find() -> Option<Source> {
    let (root, id) = (root()?, id());
    let mut best: Option<Source> = None;
    for (folder, browser) in BROWSERS {
        for profile in folders(&root.join(folder)) {
            for path in folders(&profile.join("Extensions").join(&id)) {
                let version = version(&path.file_name().unwrap_or_default().to_string_lossy());
                // Its key must be the one the id stands for.
                let genuine = manifest(&path).and_then(|m| crate::host::id_of_key(m["key"].as_str()?)).as_deref() == Some(id.as_str());
                if genuine && best.as_ref().map(|b| version > b.version).unwrap_or(true) {
                    best = Some(Source { browser, path, version });
                }
            }
        }
    }
    best
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Which source and which shim a copy was made from.
fn stamp(source: &Source) -> String {
    // Raise when prepare() itself changes.
    const FORM: u32 = 2;
    let sum = SHIM.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    format!("{:?} {FORM} {sum}", source.version)
}

/// Make or refresh Dim's copy inside `dir`. Returns its path.
pub fn prepare(source: &Source, dir: &Path) -> std::io::Result<PathBuf> {
    let (done, fresh, old) = (dir.join(FOLDER), dir.join("1password-app.new"), dir.join("1password-app.old"));
    let stamp = stamp(source);
    if std::fs::read_to_string(done.join("dim-source")).ok().as_deref() == Some(&stamp) {
        return Ok(done);
    }
    let bad = |what: &str| std::io::Error::other(what.to_string());
    let _ = std::fs::remove_dir_all(&fresh);
    copy(&source.path, &fresh)?;
    let mut m = manifest(&fresh).ok_or_else(|| bad("no manifest"))?;
    let worker = m["background"]["service_worker"].as_str().ok_or_else(|| bad("no background"))?.to_string();
    // A page, not a service worker: WebKit runs extension workers on the
    // main thread, where opening a WebSocket waits for itself forever.
    m["background"] = json!({"scripts": ["dim-background.js"], "type": "module", "persistent": false});
    std::fs::write(fresh.join("manifest.json"), m.to_string())?;
    std::fs::write(fresh.join("dim-shim.js"), SHIM)?;
    std::fs::write(fresh.join("dim-background.js"), format!("import \"./dim-shim.js\";\nimport \"./dim-start.js\";\nimport {};\n", json!(format!("./{}", worker.trim_start_matches('/')))))?;
    // Before its own code runs, so only connections of an earlier start are
    // dropped.
    std::fs::write(fresh.join("dim-start.js"), "chrome.runtime.sendNativeMessage(\"\", { name: \"background-started\" }).catch(() => {});\n")?;
    for page in ["popup/index.html", "app/app.html"] {
        if let Ok(html) = std::fs::read_to_string(fresh.join(page)) {
            std::fs::write(fresh.join(page), html.replacen("<head>", "<head><script src=\"/dim-shim.js\"></script>", 1))?;
        }
    }
    std::fs::write(fresh.join("dim-source"), stamp)?;
    // Swap, so a failure part-way leaves the old copy working.
    let _ = std::fs::remove_dir_all(&old);
    if done.exists() {
        std::fs::rename(&done, &old)?;
    }
    std::fs::rename(&fresh, &done)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_win() {
        assert!(version("8.12.50.20_0") > version("8.12.48.25_0"));
        assert!(version("8.12.100.1_0") > version("8.12.50.20_0"));
    }
}
