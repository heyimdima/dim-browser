//! On-disk state: browsing history and the last session's tabs.
//! Lives in ~/Library/Application Support/Dim (or $XDG_DATA_HOME/dim).

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_HISTORY: usize = 5000;
const SAVE_EVERY: u32 = 15;

pub fn data_dir() -> PathBuf {
    // Separate profiles (and Dim's own e2e tests) via DIM_DATA_DIR.
    if let Some(d) = std::env::var_os("DIM_DATA_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Dim")
    } else if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(x).join("dim")
    } else {
        home.join(".local/share/dim")
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_atomic(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, bytes).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last: u64,
}

impl Visit {
    /// Frecency: frequent + recent wins.
    pub fn rank(&self, now: u64) -> f64 {
        let age_h = (now.saturating_sub(self.last)) as f64 / 3600.0;
        let recency = if age_h < 4.0 {
            100.0
        } else if age_h < 24.0 {
            70.0
        } else if age_h < 24.0 * 7.0 {
            50.0
        } else if age_h < 24.0 * 30.0 {
            30.0
        } else {
            10.0
        };
        recency * (1.0 + (self.visits as f64).ln())
    }
}

pub struct History {
    path: PathBuf,
    entries: Vec<Visit>,
    index: HashMap<String, usize>,
    unsaved: u32,
}

fn is_recordable(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")
}

impl History {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("history.json");
        let entries: Vec<Visit> = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut h = Self {
            path,
            entries,
            index: HashMap::new(),
            unsaved: 0,
        };
        h.reindex();
        h
    }

    fn reindex(&mut self) {
        self.index = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.url.clone(), i))
            .collect();
    }

    pub fn record(&mut self, url: &str, title: &str) {
        if !is_recordable(url) {
            return;
        }
        let t = now();
        if let Some(&i) = self.index.get(url) {
            let e = &mut self.entries[i];
            e.visits += 1;
            e.last = t;
            if !title.is_empty() {
                e.title = title.to_string();
            }
        } else {
            self.index.insert(url.to_string(), self.entries.len());
            self.entries.push(Visit {
                url: url.to_string(),
                title: title.to_string(),
                visits: 1,
                last: t,
            });
        }
        self.unsaved += 1;
        if self.unsaved >= SAVE_EVERY {
            self.save();
        }
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(&i) = self.index.get(url) {
            if !title.is_empty() && self.entries[i].title != title {
                self.entries[i].title = title.to_string();
                self.unsaved += 1;
            }
        }
    }

    /// Forget one page.
    pub fn remove(&mut self, url: &str) {
        if self.index.contains_key(url) {
            self.entries.retain(|e| e.url != url);
            self.reindex();
            self.save();
        }
    }

    /// Forget everything (and write the empty history to disk).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
        self.save();
    }

    pub fn entries(&self) -> &[Visit] {
        &self.entries
    }

    pub fn save(&mut self) {
        if self.entries.len() > MAX_HISTORY {
            let t = now();
            self.entries
                .sort_by(|a, b| b.rank(t).total_cmp(&a.rank(t)));
            self.entries.truncate(MAX_HISTORY);
            self.reindex();
        }
        if let Ok(bytes) = serde_json::to_vec(&self.entries) {
            write_atomic(&self.path, &bytes);
        }
        self.unsaved = 0;
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Session {
    pub urls: Vec<String>,
    /// Titles of those tabs, so restored (not yet loaded) tabs read well.
    #[serde(default)]
    pub titles: Vec<String>,
    pub active: usize,
    /// Window bounds [x, y, width, height] in screen DIPs.
    #[serde(default)]
    pub bounds: Option<[i32; 4]>,
}

impl Session {
    pub fn load(dir: &Path) -> Self {
        fs::read(dir.join("session.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            write_atomic(&dir.join("session.json"), &bytes);
        }
    }
}

/// User settings (`config.json` in the data folder). Unknown or missing
/// keys fall back to defaults, so the file can be edited by hand.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Tabs in a left sidebar (like Arc) instead of the top tab bar.
    pub vertical_tabs: bool,
    /// Whether that sidebar is showing.
    pub sidebar_visible: bool,
    pub sidebar_width: i32,
    /// Search URL; the query is appended.
    pub search_url: String,
    /// Minutes before an untouched background tab may sleep (0 = never).
    pub sleep_after_minutes: u64,
    /// Ask GitHub once a day whether a newer Dim exists.
    pub check_for_updates: bool,
    /// Block ads and trackers.
    pub block_trackers: bool,
    /// Spaces in the top bar are dots until the pointer is over them
    /// (off: their names always show).
    pub spaces_dots: bool,
    /// Short animations and trackpad taps when switching spaces, moving
    /// tabs and opening the sidebar.
    pub motion: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            vertical_tabs: false,
            sidebar_visible: true,
            sidebar_width: 220,
            search_url: crate::omnibox::SEARCH_URL.to_string(),
            sleep_after_minutes: 15,
            check_for_updates: true,
            block_trackers: true,
            spaces_dots: true,
            motion: true,
        }
    }
}

impl Config {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("config.json")
    }

    pub fn load(dir: &Path) -> Self {
        let mut c: Config = fs::read(Self::path(dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        c.sidebar_width = c.sidebar_width.clamp(140, 480);
        c
    }

    pub fn save(&self, dir: &Path) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            write_atomic(&Self::path(dir), &bytes);
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

/// Bookmarks (`bookmarks.json`), in the order they were added.
pub struct Bookmarks {
    path: PathBuf,
    items: Vec<Bookmark>,
}

impl Bookmarks {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("bookmarks.json");
        let items = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self { path, items }
    }

    pub fn items(&self) -> &[Bookmark] {
        &self.items
    }

    pub fn contains(&self, url: &str) -> bool {
        self.items.iter().any(|b| b.url == url)
    }

    /// Add or remove; returns true if the page is bookmarked afterwards.
    pub fn toggle(&mut self, url: &str, title: &str) -> bool {
        let had = self.contains(url);
        if had {
            self.items.retain(|b| b.url != url);
        } else {
            self.items.push(Bookmark { url: url.to_string(), title: title.to_string() });
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.items) {
            write_atomic(&self.path, &bytes);
        }
        !had
    }
}
