//! Update check: asks GitHub which Dim release is newest. At most once a
//! day automatically (config: check_for_updates), or on demand. Sends
//! nothing about the user; it is a plain GET of the public releases API.

use crate::ui::{Action, dispatch};
use cef::*;
use std::{
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const RELEASES_API: &str = "https://api.github.com/repos/heyimdima/dim-browser/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/heyimdima/dim-browser/releases/latest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 24 * 60 * 60;

pub enum Outcome {
    /// A newer version exists.
    Newer(String),
    UpToDate,
    Failed,
}

/// The newer version, if `tag` (e.g. "v0.2.0") is ahead of this build.
pub fn newer_than_current(tag: &str) -> Option<String> {
    let latest = semver::Version::parse(tag.trim().trim_start_matches('v')).ok()?;
    let current = semver::Version::parse(VERSION).ok()?;
    (latest > current).then(|| latest.to_string())
}

fn fetch() -> Outcome {
    // DIM_UPDATE_URL lets tests point at a local file.
    let url = std::env::var("DIM_UPDATE_URL").unwrap_or_else(|_| RELEASES_API.to_string());
    let out = Command::new("curl")
        .args(["-fsSL", "-m", "10", "-H", "Accept: application/vnd.github+json", &url])
        .output();
    let Ok(out) = out else { return Outcome::Failed };
    if !out.status.success() {
        return Outcome::Failed;
    }
    let tag = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .ok()
        .and_then(|v| v["tag_name"].as_str().map(str::to_string));
    match tag {
        Some(tag) => newer_than_current(&tag).map_or(Outcome::UpToDate, Outcome::Newer),
        None => Outcome::Failed,
    }
}

type Pending = Arc<Mutex<Option<(Outcome, bool)>>>;

wrap_task! {
    struct ResultTask {
        result: Pending,
    }

    impl Task {
        fn execute(&self) {
            if let Some((outcome, manual)) = self.result.lock().ok().and_then(|mut r| r.take()) {
                dispatch(Action::UpdateChecked { outcome, manual });
            }
        }
    }
}

/// Check in the background; the answer arrives as `Action::UpdateChecked`.
pub fn check(manual: bool) {
    std::thread::Builder::new()
        .name("dim-update".into())
        .spawn(move || {
            let outcome = fetch();
            let mut task = ResultTask::new(Arc::new(Mutex::new(Some((outcome, manual)))));
            post_task(ThreadId::UI, Some(&mut task));
        })
        .ok();
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The once-a-day automatic check (skipped if one ran in the last 24 h).
pub fn check_daily(data_dir: &Path) {
    if std::env::var_os("DIM_NO_UPDATE_CHECK").is_some() {
        return;
    }
    let stamp = data_dir.join("last-update-check");
    let last = std::fs::read_to_string(&stamp).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
    if now().saturating_sub(last) < DAY {
        return;
    }
    let _ = std::fs::write(&stamp, now().to_string());
    // Let startup finish first.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(8));
        check(false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert_eq!(newer_than_current("v99.0.0"), Some("99.0.0".into()));
        assert_eq!(newer_than_current(&format!("v{VERSION}")), None);
        assert_eq!(newer_than_current("v0.0.1"), None);
        assert_eq!(newer_than_current("nonsense"), None);
    }
}
