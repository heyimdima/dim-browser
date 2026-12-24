//! On-disk state: how files are read and written, browsing history, the last
//! session's tabs and the settings.
//! Lives in ~/Library/Application Support/Dim (or $XDG_DATA_HOME/dim).
//!
//! Every file is replaced in one step, by a queue of its own, so neither a
//! crash nor a slow disk is felt, and a file that cannot be read is kept
//! aside rather than written over.

use dispatch2::{DispatchQueue, DispatchRetained};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Pages remembered. The palette looks through all of them at every key, on
/// the main thread: 10,000 take it 6 to 8 ms, which still fits in a frame at
/// 120 Hz, and 20,000 take twice that. (See `history_costs`. Reading them at
/// launch is 3 ms, and the file is under 2 MB.)
const MAX_HISTORY: usize = 10_000;
/// The whole history is written each time, so not more often than this.
const HISTORY_REST: Duration = Duration::from_secs(5);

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

/// Is this the profile people use every day? Without DIM_DATA_DIR it always is:
/// WebKit's own cookies and logins go with it. Else by the folder, whatever
/// way leads there.
fn everyday(given: Option<&Path>, usual: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(given) = given else { return true };
    match (fs::metadata(given), fs::metadata(usual)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => given == usual,
    }
}

/// Testing lets another program steer Dim and answers for the user when a site
/// or an extension asks for something. Never where they are signed in: there,
/// Dim starts as if none of it had been asked for. Call before anything else.
pub fn no_tests_on_everyday_profile() {
    let given = std::env::var_os("DIM_DATA_DIR").map(PathBuf::from);
    let usual = PathBuf::from(objc2_foundation::NSHomeDirectory().to_string()).join("Library/Application Support/Dim");
    if !everyday(given.as_deref(), &usual) {
        return;
    }
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(|n| n.starts_with("DIM_TEST") || n == "DIM_ALLOW_CONTROL") {
            eprintln!("dim: {} is ignored: it needs a DIM_DATA_DIR of its own", name.display());
            // SAFETY: at the very start of `main` there is no other thread.
            unsafe { std::env::remove_var(&name) };
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Replace a file in one step: after a crash there is the old one or the new
/// one, never half of it. Only the user can read it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // Someone may keep their config.json elsewhere, with a link here.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = with_suffix(path, ".tmp");
    let _ = fs::remove_file(&tmp);
    let written = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    written.and_then(|_| fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Writes happen here, one after the other in the order they were asked for.
fn queue() -> &'static DispatchQueue {
    static QUEUE: OnceLock<DispatchRetained<DispatchQueue>> = OnceLock::new();
    QUEUE.get_or_init(|| DispatchQueue::new("dim.files", None))
}

/// What each file was last written with, to leave it alone when nothing
/// changed.
static WRITTEN: Mutex<Option<HashMap<PathBuf, u64>>> = Mutex::new(None);

/// Write what `make` returns to `path`, in the background.
fn write_soon(path: PathBuf, make: impl FnOnce() -> serde_json::Result<Vec<u8>> + Send + 'static) {
    queue().exec_async(move || {
        let Ok(bytes) = make() else { return };
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let hash = hasher.finish();
        let Ok(mut written) = WRITTEN.lock() else { return };
        let written = written.get_or_insert_default();
        if written.get(&path) == Some(&hash) && path.exists() {
            return;
        }
        match write_atomic(&path, &bytes) {
            Ok(()) => {
                written.insert(path, hash);
            }
            Err(e) => {
                written.remove(&path);
                eprintln!("dim: {} was not saved: {e}", path.display());
            }
        }
    });
}

/// Save `value` as JSON, in the background. Does nothing if the file already
/// says so.
pub fn save<T: Serialize + Send + 'static>(path: PathBuf, value: T) {
    write_soon(path, move || serde_json::to_vec_pretty(&value));
}

/// Wait until everything saved so far is on disk.
pub fn finish() {
    queue().exec_sync(|| {});
}

/// Files that could not be read, for telling the user.
static SET_ASIDE: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn take_set_aside() -> Vec<String> {
    SET_ASIDE.lock().map(|mut names| std::mem::take(&mut *names)).unwrap_or_default()
}

/// Read a JSON file. `None` if there is none, or if it makes no sense: then
/// it is first renamed to `<name>.bad`, so that the next save cannot take
/// its place.
pub fn load<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let problem = match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => return Some(value),
            Err(e) => e.to_string(),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => e.to_string(),
    };
    // An earlier one is kept too, up to a point.
    let aside = (1..10).map(|n| with_suffix(path, &if n == 1 { ".bad".into() } else { format!(".bad{n}") })).find(|p| !p.exists());
    let aside = aside.unwrap_or_else(|| with_suffix(path, ".bad9"));
    let kept = fs::rename(path, &aside).is_ok();
    eprintln!("dim: {} could not be read ({problem}); {}", path.display(), if kept { "kept aside" } else { "left as it is" });
    if let (true, Some(name), Ok(mut names)) = (kept, aside.file_name(), SET_ASIDE.lock()) {
        names.push(name.to_string_lossy().into_owned());
    }
    None
}

/// Whether a damaged version of this file was kept aside.
pub fn has_bad(path: &Path) -> bool {
    with_suffix(path, ".bad").exists()
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Visit {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "once")]
    pub visits: u32,
    #[serde(default)]
    pub last: u64,
}

fn once() -> u32 {
    1
}

/// A site on the start page.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub name: String,
    pub url: String,
}

/// The site an address is of: its host, with the port so that a local server
/// has its own, but without "www.".
pub fn site_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    Some(host.strip_prefix("www.").unwrap_or(host)).filter(|h| !h.is_empty() && !h.contains('@'))
}

/// The sites visited most. Not where one only signs in, nor a local server
/// that was not used in the last day: it is probably gone. A site and its
/// languages ("en.") count as one, and open where one is most.
pub fn top_sites(entries: &[Visit], now: u64, max: usize) -> Vec<Site> {
    struct Seen<'a> {
        rank: f64,
        best: f64,
        last: u64,
        url: &'a str,
    }
    let mut sites: HashMap<&str, Seen> = HashMap::new();
    for v in entries {
        let Some(site) = site_of(&v.url) else { continue };
        let rank = v.rank(now);
        let e = sites.entry(site).or_insert(Seen { rank: 0.0, best: 0.0, last: 0, url: &v.url });
        e.rank += rank;
        e.last = e.last.max(v.last);
        if rank > e.best {
            (e.best, e.url) = (rank, &v.url);
        }
    }
    let languages: Vec<&str> = sites.keys().copied().filter(|s| s.split_once('.').is_some_and(|(l, rest)| l.len() == 2 && sites.contains_key(rest))).collect();
    for site in languages {
        let (Some(it), Some(whole)) = (sites.remove(site), site.get(3..).and_then(|rest| sites.get_mut(rest))) else { continue };
        if it.rank > whole.rank {
            whole.url = it.url;
        }
        whole.rank += it.rank;
        whole.last = whole.last.max(it.last);
    }
    sites.retain(|site, seen| {
        let door = site.split_once('.').is_some_and(|(l, rest)| rest.contains('.') && ["accounts", "account", "login", "signin", "auth", "sso"].contains(&l));
        !door && (!is_local(site) || now.saturating_sub(seen.last) < 24 * 3600)
    });
    let mut ranked: Vec<(&str, Seen)> = sites.into_iter().collect();
    ranked.sort_by(|a, b| b.1.rank.total_cmp(&a.1.rank).then(a.0.cmp(b.0)));
    // (Its front page: the address up to the first slash after the host.)
    let front = |url: &str| format!("{}/", &url[..url.find("://").and_then(|i| url[i + 3..].find(['/', '?', '#']).map(|j| i + 3 + j)).unwrap_or(url.len())]);
    ranked.into_iter().take(max).map(|(site, seen)| Site { name: site.to_string(), url: front(seen.url) }).collect()
}

/// Is this host on this Mac or its own network?
fn is_local(site: &str) -> bool {
    let host = site.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(site, |(h, _)| h);
    match host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback(),
        Err(_) => !host.contains('.') || host.ends_with(".local") || host.ends_with(".localhost"),
    }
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
        recency * (1.0 + (self.visits.max(1) as f64).ln())
    }
}

pub struct History {
    path: PathBuf,
    /// Shared with the queue while it writes them, so that a save copies
    /// nothing.
    entries: Arc<Vec<Visit>>,
    index: HashMap<String, usize>,
    unsaved: bool,
    saved: Option<Instant>,
}

fn is_recordable(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")
}

/// Leave out the pages least likely to be wanted again, keeping the order of
/// the rest. Of those that rank the same, the ones seen longest ago go.
fn trim(entries: &mut Vec<Visit>, max: usize, now: u64) {
    if entries.len() <= max {
        return;
    }
    let mut ranked: Vec<usize> = (0..entries.len()).collect();
    ranked.sort_by(|&a, &b| entries[b].rank(now).total_cmp(&entries[a].rank(now)).then(entries[b].last.cmp(&entries[a].last)));
    let keep: HashSet<usize> = ranked.into_iter().take(max).collect();
    let mut i = 0;
    entries.retain(|_| {
        i += 1;
        keep.contains(&(i - 1))
    });
}

impl History {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("history.json");
        let entries = load(&path).unwrap_or_default();
        let mut h = Self { path, entries: Arc::new(entries), index: HashMap::new(), unsaved: false, saved: None };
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
        let entries = Arc::make_mut(&mut self.entries);
        if let Some(&i) = self.index.get(url) {
            let e = &mut entries[i];
            e.visits = e.visits.saturating_add(1);
            e.last = t;
            if !title.is_empty() {
                e.title = title.to_string();
            }
        } else {
            self.index.insert(url.to_string(), entries.len());
            entries.push(Visit {
                url: url.to_string(),
                title: title.to_string(),
                visits: 1,
                last: t,
            });
        }
        self.unsaved = true;
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(&i) = self.index.get(url)
            && !title.is_empty() && self.entries[i].title != title {
                Arc::make_mut(&mut self.entries)[i].title = title.to_string();
                self.unsaved = true;
            }
    }

    /// Forget one page.
    pub fn remove(&mut self, url: &str) {
        if self.index.contains_key(url) {
            Arc::make_mut(&mut self.entries).retain(|e| e.url != url);
            self.reindex();
            self.unsaved = true;
            self.save();
        }
    }

    /// Forget everything (and write the empty history to disk).
    pub fn clear(&mut self) {
        self.entries = Arc::default();
        self.index.clear();
        self.unsaved = true;
        self.save();
    }

    pub fn entries(&self) -> &[Visit] {
        &self.entries
    }

    /// Save new visits, unless it was done a moment ago. False if some are
    /// still waiting.
    pub fn save_rested(&mut self) -> bool {
        if self.unsaved && self.saved.is_some_and(|t| t.elapsed() < HISTORY_REST) {
            return false;
        }
        self.save();
        true
    }

    /// Save new visits, in the background.
    pub fn save(&mut self) {
        if !self.unsaved {
            return;
        }
        // With some slack, so a full history is not sorted every time.
        if self.entries.len() > MAX_HISTORY + MAX_HISTORY / 20 {
            trim(Arc::make_mut(&mut self.entries), MAX_HISTORY, now());
            self.reindex();
        }
        let entries = self.entries.clone();
        write_soon(self.path.clone(), move || serde_json::to_vec(&*entries));
        self.unsaved = false;
        self.saved = Some(Instant::now());
    }
}

/// `session.json`: a window's tabs and where it was.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub urls: Vec<String>,
    /// Titles of those tabs, so restored (not yet loaded) tabs read well.
    pub titles: Vec<String>,
    pub active: usize,
    /// Window bounds [x, y, width, height] in screen DIPs.
    pub bounds: Option<[i32; 4]>,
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
    /// Ask GitHub once a day whether a newer Dim exists.
    pub check_for_updates: bool,
    /// Block ads and trackers.
    pub block_trackers: bool,
    /// Short animations and trackpad taps when switching spaces, moving
    /// tabs and opening the sidebar.
    pub motion: bool,
    /// The first-run tour has been shown.
    pub onboarded: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            vertical_tabs: false,
            sidebar_visible: true,
            sidebar_width: 220,
            search_url: crate::omnibox::SEARCH_URL.to_string(),
            check_for_updates: true,
            block_trackers: true,
            onboarded: false,
            motion: true,
        }
    }
}

impl Config {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("config.json")
    }

    pub fn load(dir: &Path) -> Self {
        let mut c: Config = load(&Self::path(dir)).unwrap_or_default();
        c.sidebar_width = c.sidebar_width.clamp(140, 520);
        c
    }

    pub fn save(&self, dir: &Path) {
        save(Self::path(dir), self.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A folder of its own for one test, removed afterwards.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("dim-store-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_start_page_lists_sites_not_doors() {
        let now = 1_000_000_000;
        let visit = |url: &str, visits, hours: u64| Visit { url: url.into(), title: String::new(), visits, last: now - hours * 3600 };
        let seen = [
            visit("https://www.google.com/search?q=a", 9, 1),
            visit("https://google.com/", 1, 1),
            visit("https://accounts.google.com/signin", 30, 1),
            visit("https://wikipedia.org/", 1, 1),
            visit("https://en.wikipedia.org/wiki/Moth", 5, 1),
            visit("https://x.com/home", 4, 1),
            visit("http://127.0.0.1:8977/", 20, 30),
            visit("http://localhost:3000/a?b", 3, 2),
            visit("https://login.com/", 2, 1),
            visit("https://me@evil.example/", 50, 1),
            visit("dim://history", 50, 1),
        ];
        let names = |max| top_sites(&seen, now, max).into_iter().map(|s| (s.name, s.url)).collect::<Vec<_>>();
        let want = [
            ("google.com", "https://www.google.com/"),
            ("wikipedia.org", "https://en.wikipedia.org/"),
            ("x.com", "https://x.com/"),
            ("localhost:3000", "http://localhost:3000/"),
            ("login.com", "https://login.com/"),
        ];
        assert_eq!(names(8), want.map(|(n, u)| (n.to_string(), u.to_string())));
        assert_eq!(names(2).len(), 2);
    }

    #[test]
    fn knows_what_is_local() {
        for s in ["localhost:3000", "127.0.0.1:80", "192.168.1.4", "[::1]:8080", "[::1]", "nas.local", "app.localhost:5173"] {
            assert!(is_local(s), "{s}");
        }
        for s in ["x.com", "1.1.1.1", "claude.ai:443", "locals.com"] {
            assert!(!is_local(s), "{s}");
        }
    }

    #[test]
    fn tests_never_get_the_everyday_profile() {
        let t = Temp::new("everyday");
        let (usual, own, link) = (t.0.join("Dim"), t.0.join("own"), t.0.join("link"));
        assert!(everyday(None, &usual), "no folder given: WebKit's own cookies");
        assert!(everyday(Some(&usual), &usual), "also before it exists");
        for d in [&usual, &own] {
            fs::create_dir(d).unwrap();
        }
        std::os::unix::fs::symlink(&usual, &link).unwrap();
        for way in [usual.clone(), link, own.join("../Dim"), usual.join(".")] {
            assert!(everyday(Some(&way), &usual), "{way:?}");
        }
        assert!(!everyday(Some(&own), &usual));
        assert!(!everyday(Some(&t.0.join("new")), &usual));
    }

    fn visit(url: &str, visits: u32, last: u64) -> Visit {
        Visit { url: url.into(), title: String::new(), visits, last }
    }

    #[test]
    fn a_missing_file_is_nothing_to_keep() {
        let t = Temp::new("missing");
        assert!(load::<Session>(&t.0.join("session.json")).is_none());
        assert!(t.names().is_empty());
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let t = Temp::new("damaged");
        let path = t.0.join("session.json");
        for (n, text) in ["not json", r#"{"urls":["https://a.test/"],"act"#, ""].into_iter().enumerate() {
            fs::write(&path, text).unwrap();
            assert!(load::<Session>(&path).is_none());
            assert!(!path.exists());
            // Earlier ones stay what they were.
            let aside = t.0.join(if n == 0 { "session.json.bad".into() } else { format!("session.json.bad{}", n + 1) });
            assert_eq!(fs::read_to_string(aside).unwrap(), text);
        }
        assert!(has_bad(&path));
        save(path.clone(), Session::default());
        finish();
        assert_eq!(t.names(), ["session.json", "session.json.bad", "session.json.bad2", "session.json.bad3"]);
    }

    #[test]
    fn other_versions_files_are_read() {
        let t = Temp::new("versions");
        fs::write(t.0.join("session.json"), r#"{"urls":["https://a.test/"],"active":0,"from_the_future":{"x":[1]}}"#).unwrap();
        let s: Session = load(&t.0.join("session.json")).unwrap();
        assert_eq!((s.urls.len(), s.titles.len(), s.bounds), (1, 0, None));
        // A setting Dim no longer has, and one that did not exist yet.
        fs::write(t.0.join("config.json"), r#"{"sleep_after_minutes":15,"sidebar_width":500,"vertical_tabs":true}"#).unwrap();
        let c = Config::load(&t.0);
        assert_eq!((c.sidebar_width, c.vertical_tabs, c.motion), (500, true, true));
        c.save(&t.0);
        finish();
        assert!(!fs::read_to_string(t.0.join("config.json")).unwrap().contains("sleep_after_minutes"));
        fs::write(t.0.join("history.json"), r#"[{"url":"https://a.test/"},{"url":"https://b.test/","title":"B","visits":3,"last":9,"new":1}]"#).unwrap();
        assert_eq!(History::load(&t.0).entries().len(), 2);
    }

    #[test]
    fn files_are_private_and_leave_nothing_behind() {
        let t = Temp::new("mode");
        let path = t.0.join("deep/er/file.json");
        write_atomic(&path, b"1").unwrap();
        write_atomic(&path, b"2").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"2");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_link_stays_a_link() {
        let t = Temp::new("link");
        fs::write(t.0.join("real.json"), "1").unwrap();
        std::os::unix::fs::symlink(t.0.join("real.json"), t.0.join("config.json")).unwrap();
        write_atomic(&t.0.join("config.json"), b"2").unwrap();
        assert_eq!(fs::read(t.0.join("real.json")).unwrap(), b"2");
        assert!(fs::symlink_metadata(t.0.join("config.json")).unwrap().is_symlink());
    }

    #[test]
    fn unchanged_files_are_left_alone() {
        let t = Temp::new("same");
        let path = t.0.join("a.json");
        let stamp = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        save(path.clone(), vec![1, 2]);
        finish();
        let first = stamp(&path);
        std::thread::sleep(Duration::from_millis(20));
        save(path.clone(), vec![1, 2]);
        finish();
        assert_eq!(stamp(&path), first);
        save(path.clone(), vec![1, 2, 3]);
        finish();
        assert_ne!(stamp(&path), first);
        // Gone from outside: written again.
        fs::remove_file(&path).unwrap();
        save(path.clone(), vec![1, 2, 3]);
        finish();
        assert!(path.exists());
    }

    #[test]
    fn history_survives_a_round_trip() {
        let t = Temp::new("history");
        let mut h = History::load(&t.0);
        h.record("https://a.test/", "A");
        h.record("https://a.test/", "");
        h.record("dim://history", "no");
        h.set_title("https://a.test/", "A2");
        assert!(h.save_rested());
        // The next one waits its turn, unless Dim is quitting.
        h.record("https://b.test/", "B");
        assert!(!h.save_rested());
        h.save();
        finish();
        let h = History::load(&t.0);
        let seen: Vec<_> = h.entries().iter().map(|v| (v.url.as_str(), v.title.as_str(), v.visits)).collect();
        assert_eq!(seen, [("https://a.test/", "A2", 2), ("https://b.test/", "B", 1)]);
    }

    #[test]
    fn a_full_history_forgets_the_oldest_first() {
        let now = 100 * 24 * 3600;
        let mut v = vec![visit("old", 1, 1), visit("older", 1, 0), visit("often", 50, 0), visit("new", 1, now), visit("mid", 1, 2)];
        trim(&mut v, 3, now);
        assert_eq!(v.iter().map(|v| v.url.as_str()).collect::<Vec<_>>(), ["often", "new", "mid"]);
    }

    /// Not a check: prints what histories of different sizes cost.
    /// `cargo test --release history_costs -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn history_costs() {
        let t = Temp::new("costs");
        for n in [5_000, 10_000, 20_000, 40_000] {
            let all: Vec<Visit> = (0..n).map(|i| Visit { url: format!("https://site{}.example.com/path/{i}/an-article-with-a-name?q={i}", i % 900), title: format!("Some fairly ordinary page title number {i} — Example Site"), visits: 1 + i % 9, last: 1_790_000_000 + i as u64 }).collect();
            fs::write(t.0.join("history.json"), serde_json::to_vec(&all).unwrap()).unwrap();
            let size = fs::metadata(t.0.join("history.json")).unwrap().len() / 1024;
            let mut at = Instant::now();
            let mut lap = || std::mem::replace(&mut at, Instant::now()).elapsed().as_secs_f64() * 1e3;
            let mut h = History::load(&t.0);
            let load = lap();
            let src = crate::palette::Sources { history: h.entries(), ..Default::default() };
            crate::palette::build(crate::commands::PaletteMode::All, "exam 77", &src, 9, now());
            let search = lap();
            h.record("https://new.test/", "new");
            h.save();
            let save = lap();
            finish();
            let write = lap();
            trim(&mut h.entries.to_vec(), n as usize / 2, now());
            println!("{n}: {size} KB, load {load:.1} ms, save {save:.2} ms on the main thread and {write:.1} ms behind, search {search:.1} ms, trim {:.1} ms", lap());
        }
    }
}
