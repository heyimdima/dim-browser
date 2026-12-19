//! Update check: once a day, ask GitHub whether a newer release exists and
//! say so in the status line. Nothing is downloaded or installed.
//!
//! Off with `"check_for_updates": false` in config.json or
//! `DIM_NO_UPDATE_CHECK=1`. `DIM_UPDATE_URL` points it elsewhere (tests).

use std::path::Path;
use std::time::{Duration, SystemTime};

pub const RELEASES_PAGE: &str = "https://github.com/heyimdima/dim-browser/releases/latest";
const LATEST_API: &str = "https://api.github.com/repos/heyimdima/dim-browser/releases/latest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn parse(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// The release's version if `tag` is newer than this build.
pub fn newer_than_current(tag: &str) -> Option<String> {
    let (theirs, ours) = (parse(tag)?, parse(VERSION)?);
    (theirs > ours).then(|| tag.trim().trim_start_matches('v').to_string())
}

/// Fetch the latest release tag. Blocking: call off the main thread.
pub fn latest() -> Option<String> {
    let url = std::env::var("DIM_UPDATE_URL").unwrap_or_else(|_| LATEST_API.to_string());
    let body = if let Some(path) = url.strip_prefix("file://") {
        std::fs::read(path).ok()?
    } else {
        let out = std::process::Command::new("/usr/bin/curl")
            .args(["-fsSL", "--max-time", "10", "-H", "Accept: application/vnd.github+json", "-A", "Dim"])
            .arg(&url)
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)?
    };
    let json: serde_json::Value = serde_json::from_slice(&body).ok()?;
    json.get("tag_name")?.as_str().map(str::to_string)
}

/// True at most once a day (and records that it was asked).
pub fn due(dir: &Path) -> bool {
    let stamp = dir.join("last-update-check");
    let fresh = std::fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() < Duration::from_secs(24 * 3600))
        .unwrap_or(false);
    if fresh {
        return false;
    }
    let _ = std::fs::write(&stamp, VERSION);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert_eq!(newer_than_current("v99.0.0").as_deref(), Some("99.0.0"));
        assert_eq!(newer_than_current(VERSION), None);
        assert_eq!(newer_than_current("v0.0.1"), None);
        assert_eq!(newer_than_current("nonsense"), None);
    }
}
