//! Site icons: fetched once, kept on disk. Those of private tabs are kept
//! in memory, apart from the others, and only while a private window is open.

use super::*;

/// In front of the address of a private tab's icon.
const PRIVATE: &str = "private ";
/// Larger than any icon: not worth keeping.
const MAX_BYTES: usize = 2 << 20;

/// Fetches private tabs' icons: no cookies or cache of the ordinary ones,
/// and nothing written to disk.
fn private_session() -> Retained<NSURLSession> {
    thread_local! {
        static SESSION: Retained<NSURLSession> = NSURLSession::sessionWithConfiguration(&NSURLSessionConfiguration::ephemeralSessionConfiguration());
    }
    SESSION.with(|s| s.clone())
}

impl App {
    pub(super) fn want_icon(&mut self, id: u32, url: String) {
        let Some(i) = self.index_of(id) else { return };
        // Fell asleep meanwhile: it keeps the icon it has.
        if self.w.tabs[i].pending.is_some() {
            return;
        }
        // The page names it, so not just anything.
        let known = ["https://", "http://", "data:image/"].iter().any(|k| url.starts_with(k));
        let key = match (known, self.w.private) {
            (false, _) => String::new(),
            (_, true) => format!("{PRIVATE}{url}"),
            (_, false) => url.clone(),
        };
        self.w.tabs[i].icon_url = key.clone();
        if key.is_empty() || self.icons.contains_key(&key) {
            self.paint_tabs();
            return;
        }
        let Some(nsurl) = NSURL::URLWithString(&ns(&url)) else { return };
        let session = if self.w.private { private_session() } else { NSURLSession::sharedSession() };
        let block = RcBlock::new(move |data: *mut NSData, _resp: *mut NSURLResponse, _err: *mut NSError| {
            let bytes = unsafe { data.as_ref() }.map(|d| d.to_vec()).unwrap_or_default();
            let key = key.clone();
            dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::Icon(key, bytes)));
        });
        let task = unsafe { session.dataTaskWithURL_completionHandler(&nsurl, &block) };
        task.resume();
    }

    pub(super) fn got_icon(&mut self, url: String, bytes: Vec<u8>) {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return;
        }
        let private = url.starts_with(PRIVATE);
        // Its window may have closed while it was on its way.
        if private && !self.w.private && !self.others.iter().any(|w| w.private) {
            return;
        }
        let data = NSData::with_bytes(&bytes);
        if let Some(img) = NSImage::initWithData(NSImage::alloc(), &data) {
            // Keep a copy on disk for tabs restored asleep.
            let path = self.icon_file(&url);
            if let Some(dir) = path.parent().filter(|_| !private) {
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::write(path, &bytes);
            }
            self.icons.insert(url, img);
            self.each_win(|a| a.paint_tabs());
        }
    }

    fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        std::iter::once(&self.w).chain(&self.others).flat_map(|w| &w.tabs)
    }

    /// The current, private window is closing. With the last one go the icons.
    pub(super) fn forget_private_icons(&mut self) {
        if !self.others.iter().any(|w| w.private) {
            self.icons.retain(|url, _| !url.starts_with(PRIVATE));
        }
    }

    /// Where an icon is cached: `<data>/icons/<hash of its address>`.
    pub(super) fn icon_file(&self, url: &str) -> std::path::PathBuf {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in url.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
        self.data_dir.join("icons").join(format!("{h:016x}"))
    }

    pub(super) fn load_saved_icon(&mut self, url: &str) {
        if self.icons.contains_key(url) {
            return;
        }
        let Ok(bytes) = std::fs::read(self.icon_file(url)) else { return };
        if let Some(img) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&bytes)) {
            self.icons.insert(url.to_string(), img);
        }
    }

    /// Drop cached icons no open tab uses that are older than 60 days.
    pub(super) fn prune_icons(&self) {
        let keep: std::collections::HashSet<std::path::PathBuf> = self.all_tabs().filter(|t| !t.icon_url.is_empty() && !t.icon_url.starts_with(PRIVATE)).map(|t| self.icon_file(&t.icon_url)).collect();
        let dir = self.data_dir.join("icons");
        std::thread::spawn(move || {
            let old = std::time::Duration::from_secs(60 * 24 * 3600);
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let stale = entry.metadata().and_then(|m| m.modified()).map(|t| t.elapsed().unwrap_or_default() > old).unwrap_or(false);
                if stale && !keep.contains(&path) {
                    let _ = std::fs::remove_file(path);
                }
            }
        });
    }
}
