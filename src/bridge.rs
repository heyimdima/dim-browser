//! 1Password's extension for Firefox, which can talk to the 1Password app
//! (the Safari one only reaches it through Safari). Dim gets it from
//! Mozilla's add-ons site and keeps it up to date, running its own copy with
//! what WebKit lacks filled in by ext-shim.js.
//!
//! In the extensions folder: FOLDER is the copy in use, `.next` an update
//! waiting for the next launch, `.old` the copy before the last update until
//! the new one has started, and `.bad` names a version that did not start.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const SHIM: &str = include_str!("../resources/ext-shim.js");
/// For every page that people see.
const STYLES: &str = include_str!("../resources/ext-styles.js");
/// Runs before the extension's own code, so "started" drops only the
/// connections of an earlier start. Then says whether that code loaded.
const START: &str = r#"(() => {
  const tell = name => chrome.runtime.sendNativeMessage("", { name }).catch(() => {});
  let failed = false;
  tell("background-started");
  addEventListener("error", () => { failed = true; }, true);
  // Importing a module again gives the same one, or what went wrong with it.
  addEventListener("load", () => Promise.all([...document.querySelectorAll("script[type=module][src]")].map(s => import(s.src)))
    .catch(() => { failed = true; })
    .then(() => tell(failed ? "background-failed" : "background-ready")));
})();
"#;
/// The copy's folder.
pub const FOLDER: &str = "1password-app";
/// Raise when adapt() changes, to have the copy made anew.
const FORM: u32 = 4;
/// Look for a new version this often.
const EVERY: Duration = Duration::from_secs(12 * 3600);

struct Addon {
    id: &'static str,
    /// The desktop program it is for.
    program: &'static str,
    /// Describes the current version.
    info: String,
    /// Where its file may come from.
    files: String,
}

fn addon() -> Option<Addon> {
    if std::env::var_os("DIM_TEST").is_some() {
        let base = std::env::var("DIM_TEST_ADDONS").ok()?;
        return Some(Addon { id: "{dim-bridge-test}", program: "dim.echo", info: format!("{base}/info.json"), files: format!("{base}/") });
    }
    Some(Addon {
        id: "{d634138d-c276-4fc8-924b-40a0ea21d284}",
        program: "com.1password.1password",
        info: "https://addons.mozilla.org/api/v5/addons/addon/%7Bd634138d-c276-4fc8-924b-40a0ea21d284%7D/".into(),
        files: "https://addons.mozilla.org/".into(),
    })
}

/// Is the desktop program here, and would it accept the extension?
pub fn available() -> bool {
    addon().is_some_and(|a| crate::host::accepts(a.program, a.id))
}

/// The folder of the copy in use, in the one place Dim keeps it.
pub fn home() -> PathBuf {
    at(&crate::store::data_dir().join("extensions"), "")
}

/// Is what is there a copy Dim made, not something put in its place?
pub fn made_here() -> bool {
    let copy = home();
    std::fs::symlink_metadata(&copy).is_ok_and(|m| m.is_dir()) && marked(&stamp_of(&copy))
}

/// Does this read like a stamp, by any version of Dim?
fn marked(stamp: &str) -> bool {
    matches!(stamp.split(' ').collect::<Vec<_>>()[..], [version, "firefox", form] if !version.is_empty() && form.parse::<u32>().is_ok())
}

fn at(dir: &Path, end: &str) -> PathBuf {
    dir.join(format!("{FOLDER}{end}"))
}

fn stamp(version: &str) -> String {
    format!("{version} firefox {FORM}")
}

fn stamp_of(copy: &Path) -> String {
    std::fs::read_to_string(copy.join("dim-source")).unwrap_or_default()
}

fn curl(url: &str, limit: &str) -> Command {
    let mut c = Command::new("/usr/bin/curl");
    // Redirects too must stay encrypted. Tests read from disk.
    let kinds = if std::env::var_os("DIM_TEST").is_some() { "=file" } else { "=https" };
    c.args(["-fsSL", "--proto", kinds, "--proto-redir", kinds, "--max-time", limit]).arg(url);
    c
}

/// Get the newest version, unless it is here already or is known to be bad.
/// Runs on a background thread. `now` skips the wait between two looks.
pub fn fetch(dir: &Path, now: bool) -> Result<(), String> {
    let addon = addon().ok_or("no source")?;
    let current = stamp_of(&at(dir, ""));
    let checked = at(dir, ".checked");
    let recent = std::fs::metadata(&checked).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t < EVERY);
    if !now && recent && current.ends_with(&stamp("")) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let out = curl(&addon.info, "30").output().map_err(|e| e.to_string())?;
    let info: Value = serde_json::from_slice(&out.stdout).map_err(|_| "the add-ons site did not answer")?;
    if info["guid"].as_str() != Some(addon.id) {
        return Err("the add-ons site named another extension".into());
    }
    let latest = &info["current_version"];
    let version = latest["version"].as_str().ok_or("no version")?;
    let url = latest["file"]["url"].as_str().filter(|u| u.starts_with(&addon.files)).ok_or("no file")?;
    let hash = latest["file"]["hash"].as_str().and_then(|h| h.strip_prefix("sha256:")).ok_or("no checksum")?;
    let _ = std::fs::write(&checked, "");
    let wanted = stamp(version);
    let bad = std::fs::read_to_string(at(dir, ".bad")).unwrap_or_default();
    if current == wanted || stamp_of(&at(dir, ".next")) == wanted || bad == wanted {
        return Ok(());
    }
    let (file, part) = (at(dir, ".xpi"), at(dir, ".part"));
    let _ = std::fs::remove_dir_all(&part);
    let made = (|| {
        let ok = curl(url, "300").arg("-o").arg(&file).status().is_ok_and(|s| s.success());
        let bytes = std::fs::read(&file).ok().filter(|_| ok).ok_or("the download failed")?;
        if crate::host::sha256(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>() != hash {
            return Err("the download does not match its checksum".to_string());
        }
        let ok = Command::new("/usr/bin/unzip").arg("-q").arg(&file).arg("-d").arg(&part).status().is_ok_and(|s| s.success());
        if !ok {
            return Err("the download could not be unpacked".into());
        }
        adapt(&part, addon.id, version)
    })();
    let _ = std::fs::remove_file(&file);
    let next = at(dir, ".next");
    let _ = std::fs::remove_dir_all(&next);
    let made = made.and_then(|_| std::fs::rename(&part, &next).map_err(|e| e.to_string()));
    let _ = std::fs::remove_dir_all(&part);
    made
}

/// Add Dim's scripts to an unpacked extension.
fn adapt(copy: &Path, id: &str, version: &str) -> Result<(), String> {
    let bytes = std::fs::read(copy.join("manifest.json")).map_err(|e| e.to_string())?;
    let m: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let named = ["browser_specific_settings", "applications"].iter().any(|k| m[*k]["gecko"]["id"].as_str() == Some(id));
    if !named || m["version"].as_str() != Some(version) {
        return Err("the download is another extension".into());
    }
    let background = m["background"]["page"].as_str().ok_or("it has no background page")?.trim_start_matches('/');
    let insert = |page: &str, scripts: &str| {
        let html = std::fs::read_to_string(copy.join(page)).map_err(|e| format!("{page}: {e}"))?;
        if !html.contains("<head>") {
            return Err(format!("{page} has no head"));
        }
        std::fs::write(copy.join(page), html.replacen("<head>", &format!("<head>{scripts}"), 1)).map_err(|e| e.to_string())
    };
    let shim = "<script src=\"/dim-shim.js\"></script>";
    insert(background, &format!("{shim}<script src=\"/dim-start.js\"></script>"))?;
    let styles = "<script src=\"/dim-styles.js\"></script>";
    insert("popup/index.html", &format!("{shim}{styles}"))?;
    insert("app/app.html", &format!("{shim}{styles}"))?;
    // The boxes it shows on web pages: inline/<name>/<name>.html. It works
    // without this, so a new layout is no reason to refuse an update.
    for entry in std::fs::read_dir(copy.join("inline")).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let _ = insert(&format!("inline/{name}/{name}.html"), styles);
    }
    write_scripts(copy).and_then(|_| std::fs::write(copy.join("dim-source"), stamp(version))).map_err(|e| e.to_string())
}

fn write_scripts(copy: &Path) -> std::io::Result<()> {
    std::fs::write(copy.join("dim-shim.js"), SHIM)?;
    std::fs::write(copy.join("dim-styles.js"), STYLES)?;
    std::fs::write(copy.join("dim-start.js"), START)
}

/// Put a waiting update in use. Only while the extension is not running.
pub fn settle(dir: &Path) -> PathBuf {
    let (here, next, old) = (at(dir, ""), at(dir, ".next"), at(dir, ".old"));
    if stamp_of(&next).ends_with(&stamp("")) {
        if here.exists() {
            let _ = std::fs::remove_dir_all(&old);
            let _ = std::fs::rename(&here, &old);
        }
        if std::fs::rename(&next, &here).is_err() && old.exists() {
            let _ = std::fs::rename(&old, &here);
        }
    } else if !here.exists() && old.exists() {
        // Interrupted between the two renames above.
        let _ = std::fs::rename(&old, &here);
    }
    // This Dim's own scripts, also when only Dim was updated.
    if stamp_of(&here).ends_with(&stamp("")) {
        let _ = write_scripts(&here);
    }
    here
}

/// The copy in use has started: the one before it is no longer needed.
pub fn started(dir: &Path) {
    let _ = std::fs::remove_dir_all(at(dir, ".old"));
}

/// Is there a copy to go back to?
pub fn can_go_back(dir: &Path) -> bool {
    at(dir, ".old").join("manifest.json").is_file()
}

/// Go back to the copy before the last update, and skip that update. Only
/// while the extension is not running.
pub fn go_back(dir: &Path) -> std::io::Result<()> {
    let (here, old) = (at(dir, ""), at(dir, ".old"));
    std::fs::write(at(dir, ".bad"), stamp_of(&here))?;
    std::fs::remove_dir_all(&here)?;
    std::fs::rename(&old, &here)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(dir: &Path, end: &str, version: &str) {
        std::fs::create_dir_all(at(dir, end)).unwrap();
        std::fs::write(at(dir, end).join("dim-source"), stamp(version)).unwrap();
        std::fs::write(at(dir, end).join("manifest.json"), "{}").unwrap();
    }

    #[test]
    fn its_own_copies_are_marked() {
        assert!(marked(&stamp("8.10.1")) && marked("8.9.0 firefox 1"));
        assert!(!marked("") && !marked("firefox 4") && !marked("8.9.0 chrome 4") && !marked("8.9.0 firefox"));
    }

    #[test]
    fn updates_and_going_back() {
        let dir = std::env::temp_dir().join(format!("dim-bridge-{}", std::process::id()));
        copy(&dir, "", "1.0");
        copy(&dir, ".next", "1.1");
        assert_eq!(stamp_of(&settle(&dir)), stamp("1.1"));
        assert!(can_go_back(&dir));
        go_back(&dir).unwrap();
        assert_eq!(stamp_of(&settle(&dir)), stamp("1.0"));
        assert_eq!(std::fs::read_to_string(at(&dir, ".bad")).unwrap(), stamp("1.1"));
        assert!(!can_go_back(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
