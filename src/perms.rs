//! Per-site answers to "may this site use the camera / microphone /
//! location?", kept in `permissions.json`.
//!
//! Held outside the app state because WebKit asks from callbacks that must
//! answer while a handler may be running.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

#[derive(Default)]
struct Store {
    path: PathBuf,
    /// origin -> (what -> allowed)
    sites: BTreeMap<String, BTreeMap<String, bool>>,
}

pub fn load(dir: &std::path::Path) {
    let path = dir.join("permissions.json");
    let sites = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    STORE.with(|s| *s.borrow_mut() = Store { path, sites });
}

fn save(store: &Store) {
    if let Ok(bytes) = serde_json::to_vec_pretty(&store.sites) {
        let _ = std::fs::write(&store.path, bytes);
    }
}

/// The remembered answer, if the site has been answered for `what`.
pub fn decision(origin: &str, what: &str) -> Option<bool> {
    STORE.with(|s| s.borrow().sites.get(origin).and_then(|m| m.get(what)).copied())
}

pub fn remember(origin: &str, what: &str, allowed: bool) {
    STORE.with(|s| {
        let mut store = s.borrow_mut();
        store.sites.entry(origin.to_string()).or_default().insert(what.to_string(), allowed);
        save(&store);
    });
}

/// Every remembered answer: (origin, what, allowed), sorted.
pub fn list() -> Vec<(String, String, bool)> {
    STORE.with(|s| s.borrow().sites.iter().flat_map(|(o, m)| m.iter().map(move |(w, a)| (o.clone(), w.clone(), *a))).collect())
}

/// Forget one answer, so the site asks again.
pub fn forget(origin: &str, what: &str) {
    STORE.with(|s| {
        let mut store = s.borrow_mut();
        if let Some(m) = store.sites.get_mut(origin) {
            m.remove(what);
            if m.is_empty() {
                store.sites.remove(origin);
            }
        }
        save(&store);
    });
}
