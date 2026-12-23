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
    sites: Sites,
    /// Answers given in private windows (by their number), never saved.
    private: BTreeMap<isize, Sites>,
}

/// origin -> (what -> allowed)
type Sites = BTreeMap<String, BTreeMap<String, bool>>;

pub fn load(dir: &std::path::Path) {
    let path = dir.join("permissions.json");
    let sites = crate::store::load(&path).unwrap_or_default();
    STORE.with(|s| *s.borrow_mut() = Store { path, sites, private: BTreeMap::new() });
}

fn save(store: &Store) {
    crate::store::save(store.path.clone(), store.sites.clone());
}

/// The remembered answer, if the site has been answered for `what`: in this
/// private window, or in an ordinary one.
pub fn decision(origin: &str, what: &str, private: Option<isize>) -> Option<bool> {
    let of = |sites: &Sites| sites.get(origin).and_then(|m| m.get(what)).copied();
    STORE.with_borrow(|s| private.and_then(|w| s.private.get(&w)).and_then(of).or_else(|| of(&s.sites)))
}

/// Keep an answer: for good, or as long as private window `private` is open.
pub fn remember(origin: &str, what: &str, allowed: bool, private: Option<isize>) {
    STORE.with_borrow_mut(|s| {
        let sites = match private {
            Some(window) => s.private.entry(window).or_default(),
            None => &mut s.sites,
        };
        sites.entry(origin.to_string()).or_default().insert(what.to_string(), allowed);
        if private.is_none() {
            save(s);
        }
    });
}

/// A private window closed: forget what was answered there.
pub fn forget_window(window: isize) {
    STORE.with_borrow_mut(|s| s.private.remove(&window));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_answers_stay_in_their_window() {
        let dir = std::env::temp_dir().join(format!("dim-perms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        load(&dir);
        let site = "https://a.example";
        remember(site, "camera", true, Some(7));
        assert_eq!(decision(site, "camera", Some(7)), Some(true));
        assert_eq!(decision(site, "camera", Some(8)), None);
        assert_eq!(decision(site, "camera", None), None);
        assert!(list().is_empty() && !dir.join("permissions.json").exists());
        forget_window(7);
        assert_eq!(decision(site, "camera", Some(7)), None);
        remember(site, "camera", false, None);
        assert_eq!(decision(site, "camera", Some(8)), Some(false));
        crate::store::finish();
        load(&dir);
        assert_eq!(decision(site, "camera", None), Some(false));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
