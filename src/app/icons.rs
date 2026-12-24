//! Site icons: fetched once, kept on disk. Those of private tabs are kept
//! in memory, apart from the others, and only while a private window is open.

use super::*;

/// In front of the address of a private tab's icon.
const PRIVATE: &str = "private ";
/// In front of the name of a file with a site's icon, for the start page.
const SITE: &str = "site-";
/// Larger than any icon: not worth keeping.
const MAX_BYTES: usize = 2 << 20;
/// How long the start page's icon of a site is good for, once seen.
const SITE_ICON_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);
/// The start page's icons are this many pixels wide.
const SITE_ICON_PX: isize = 64;

/// An icon as a small PNG.
fn small_png(icon: &NSImage) -> Option<Vec<u8>> {
    let px = SITE_ICON_PX;
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), px, px, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    icon.drawInRect(rect(0.0, 0.0, px as f64, px as f64));
    NSGraphicsContext::restoreGraphicsState_class();
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(png.to_vec())
}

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
            self.keep_site_icon(i);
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
            let key = url.clone();
            self.icons.insert(url, img);
            self.each_win(|a| {
                for i in (0..a.w.tabs.len()).filter(|&i| a.w.tabs[i].icon_url == key) {
                    a.keep_site_icon(i);
                }
                a.paint_tabs();
            });
        }
    }

    /// Keep the icon of tab `i` as that of its site, for the start page.
    fn keep_site_icon(&self, i: usize) {
        let tab = &self.w.tabs[i];
        let (false, Some(site), Some(icon)) = (self.w.private, store::site_of(&tab.url), self.icons.get(&tab.icon_url)) else { return };
        let path = self.site_icon_file(site);
        let fresh = std::fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() < SITE_ICON_AGE);
        if !fresh && let Some(png) = small_png(icon) {
            let _ = std::fs::write(path, png);
        }
    }

    /// The icon the start page shows for a site.
    pub(super) fn site_icon(&self, site: &store::Site) -> Option<Vec<u8>> {
        let there = store::site_of(&site.url).into_iter().chain([site.name.as_str()]);
        let kept = there.clone().filter_map(|s| std::fs::read(self.site_icon_file(s)).ok()).find(|b| !b.is_empty());
        // Not visited since these are kept, but an open tab may have it.
        kept.or_else(|| {
            let open = |t: &&Tab| !t.icon_url.starts_with(PRIVATE) && store::site_of(&t.url).is_some_and(|s| there.clone().any(|it| it == s));
            small_png(self.all_tabs().filter(open).find_map(|t| self.icons.get(&t.icon_url))?)
        })
    }

    fn site_icon_file(&self, site: &str) -> std::path::PathBuf {
        let file = self.icon_file(site);
        file.with_file_name(format!("{SITE}{}", file.file_name().unwrap_or_default().display()))
    }

    /// The history was cleared, and which sites were visited goes with it.
    pub(super) fn forget_site_icons(&self) {
        for entry in std::fs::read_dir(self.data_dir.join("icons")).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(SITE) {
                let _ = std::fs::remove_file(entry.path());
            }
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
