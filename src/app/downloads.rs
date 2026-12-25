//! Downloads and their panel.

use super::*;

pub(super) struct ActiveDownload {
    pub(super) name: String,
    pub(super) path: String,
    /// Where it came from, so it can be started again.
    pub(super) url: String,
    pub(super) download: Retained<WKDownload>,
    /// The window it was started in, and whether that is a private one: then
    /// only that window ever shows it.
    pub(super) window: isize,
    pub(super) private: bool,
    /// Being paused: WebKit has yet to say how it can continue. (It may just
    /// as well finish first.)
    pub(super) pausing: bool,
    pub(super) started: Instant,
    /// Bytes and time at the last tick, and the smoothed rate (bytes/s).
    pub(super) last_bytes: i64,
    pub(super) last_at: Instant,
    pub(super) speed: f64,
    /// What it was resumed with.
    pub(super) resumed: Option<String>,
    /// How large it is, as the server said at first (or 0).
    pub(super) size: i64,
    /// The server would not go on with it the last time.
    pub(super) refused: bool,
}

/// A download that was cancelled or failed; it can be restarted.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct StoppedDownload {
    pub(super) name: String,
    pub(super) url: String,
    pub(super) failed: bool,
    /// The partial file, and WebKit's resume data (base64) when the server
    /// allows continuing where it stopped.
    #[serde(default)]
    pub(super) path: String,
    #[serde(default)]
    pub(super) resume: Option<String>,
    /// How large all of it is, if that is known.
    #[serde(default)]
    pub(super) size: i64,
    /// The server would not go on with it.
    #[serde(default)]
    pub(super) refused: bool,
}

impl StoppedDownload {
    /// Can continue from the partial file instead of starting over.
    pub(super) fn resumable(&self) -> bool {
        self.resume.is_some() && std::path::Path::new(&self.path).exists()
    }
}

/// `downloads.json`.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct DownloadsFile {
    pub(super) done: Vec<(String, String)>,
    pub(super) stopped: Vec<StoppedDownload>,
}

/// The versions of `downloads.json`: the first was a plain list.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum AnyDownloads {
    Old(Vec<(String, String)>),
    Now(DownloadsFile),
}

/// What a row of the downloads panel refers to.
#[derive(Clone, Copy)]
pub(super) enum DownloadRow {
    Active(usize),
    Stopped(usize),
    Done(usize),
}

pub(super) struct DownloadRowView {
    pub(super) row: Retained<NSView>,
    pub(super) name: Retained<NSTextField>,
    pub(super) detail: Retained<NSTextField>,
    pub(super) track: Retained<NSView>,
    pub(super) bar: Retained<NSView>,
    pub(super) button: Retained<DimView>,
    pub(super) icon: Retained<NSImageView>,
}

/// The downloads button and the panel it opens.
pub(super) struct DownloadsUi {
    pub(super) button: Retained<DimView>,
    pub(super) button_icon: Retained<NSImageView>,
    pub(super) panel: Retained<DimView>,
    pub(super) title: Retained<NSTextField>,
    pub(super) clear: Retained<DimView>,
    pub(super) clear_text: Retained<NSTextField>,
    pub(super) empty: Retained<NSTextField>,
    pub(super) scroll: Retained<NSScrollView>,
    pub(super) list: Retained<DimView>,
    pub(super) rows: Vec<DownloadRowView>,
    /// What each visible row is, top to bottom.
    pub(super) shown: Vec<DownloadRow>,
}

pub(super) const DL_W: f64 = 340.0;
pub(super) const DL_ROW_H: f64 = 48.0;
/// Rows visible before the list scrolls.
pub(super) const DL_ROWS: usize = 8;

pub(super) fn bytes_text(n: f64) -> String {
    if n >= 1_073_741_824.0 {
        format!("{:.2} GB", n / 1_073_741_824.0)
    } else if n >= 1_048_576.0 {
        format!("{:.1} MB", n / 1_048_576.0)
    } else if n >= 1024.0 {
        format!("{:.0} KB", n / 1024.0)
    } else {
        format!("{:.0} bytes", n.max(0.0))
    }
}

impl ActiveDownload {
    pub(super) fn bytes(&self) -> (i64, i64) {
        let progress: Option<Retained<NSProgress>> = unsafe { msg_send![&*self.download, progress] };
        let (done, total) = progress.map(|p| (p.completedUnitCount(), p.totalUnitCount())).unwrap_or((0, 0));
        // A server may send all of it again instead of the rest. macOS still
        // adds that to what was there before; the file starts over.
        let kept = self.resumed.as_ref().and_then(|_| std::fs::metadata(&self.path).ok()).map(|m| m.len() as i64);
        sane(kept.unwrap_or(done), total)
    }

    /// "12.4 of 80.0 MB · 2.1 MB/s"
    pub(super) fn detail(&self) -> String {
        let (done, total) = self.bytes();
        let size = if total > 0 { format!("{} of {}", bytes_text(done as f64), bytes_text(total as f64)) } else { bytes_text(done as f64) };
        format!("{size} · {}/s", bytes_text(self.speed))
    }

    pub(super) fn fraction(&self) -> f64 {
        let (done, total) = self.bytes();
        if total > 0 { (done as f64 / total as f64).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// "42%" when the size is known, otherwise how much has arrived.
    pub(super) fn progress(&self) -> String {
        let (done, total) = self.bytes();
        if total > 0 {
            format!("{:.0}%", (done as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
        } else {
            format!("{:.1} MB", done as f64 / 1_048_576.0)
        }
    }
}

/// How much there is of how much. More than all of it means that the size the
/// server gave is wrong: then it is as good as none.
fn sane(done: i64, total: i64) -> (i64, i64) {
    (done, if done > total { 0 } else { total })
}

/// What came of resuming a download.
#[derive(PartialEq, Debug)]
enum Resumed {
    Whole,
    /// The server gave an error, which WebKit put in the place of the file.
    Refused,
    /// It is not the file it was.
    Other,
}

/// WebKit does not tell what the server answered, but it shows in the sizes:
/// of what there is now, was before, and should be (0: not known).
fn came_of(now: i64, before: i64, size: i64) -> Resumed {
    match () {
        _ if size > 0 && now == size => Resumed::Whole,
        // (No server's excuse is that long.)
        _ if now < before && now < 1 << 20 => Resumed::Refused,
        _ if size > 0 => Resumed::Other,
        _ => Resumed::Whole,
    }
}

unsafe extern "C" {
    fn clonefile(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32;
}

/// Copy a file without its contents being copied, which takes no time or
/// space, however large it is. Not every disk can.
fn clone_file(from: &str, to: &std::path::Path) -> bool {
    let (Ok(from), Ok(to)) = (std::ffi::CString::new(from), std::ffi::CString::new(to.as_os_str().as_encoded_bytes())) else { return false };
    unsafe { clonefile(from.as_ptr(), to.as_ptr(), 0) == 0 }
}

fn length(path: impl AsRef<std::path::Path>) -> i64 {
    std::fs::metadata(path).map_or(0, |m| m.len() as i64)
}

/// Where a download is saved: the Downloads folder, never overwriting.
pub fn download_target(suggested: &str) -> std::path::PathBuf {
    let dir = std::env::var_os("DIM_DOWNLOAD_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default().join("Downloads")
    });
    let _ = std::fs::create_dir_all(&dir);
    let name = suggested.replace(['/', ':'], "_");
    let name = if name.trim().is_empty() { "download".to_string() } else { name };
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    let mut path = dir.join(&name);
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("{stem} ({n}){ext}"));
    }
    path
}

pub(super) fn build_downloads(mtm: MainThreadMarker, status: &DimView) -> DownloadsUi {
    let (button, button_icon) = icon_button(mtm, Role::Downloads, "arrow.down.circle", 12.5, &rgb(MUTED, 1.0));
    button.setToolTip(Some(ns_string!("Downloads")));
    status.addSubview(&button);

    let panel = DimView::new(mtm, Role::None, 0);
    let title = label(mtm, "Downloads", &font(12.0, false, true), &rgb(TEXT, 1.0));
    panel.addSubview(&title);
    let clear = DimView::new(mtm, Role::DownloadsClear, 0);
    set_radius(&clear, 5.0);
    let clear_text = label(mtm, "Clear", &font(11.0, false, false), &rgb(MUTED, 1.0));
    clear_text.setAlignment(NSTextAlignment::Center);
    clear.addSubview(&clear_text);
    panel.addSubview(&clear);
    let empty = label(mtm, "No downloads yet", &font(12.0, false, false), &rgb(FAINT, 1.0));
    empty.setAlignment(NSTextAlignment::Center);
    panel.addSubview(&empty);
    // Rows live in a scrolling list, created as they are needed.
    let scroll = NSScrollView::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setScrollerStyle(NSScrollerStyle::Overlay);
    let list = DimView::new(mtm, Role::None, 0);
    scroll.setDocumentView(Some(&list));
    panel.addSubview(&scroll);
    let rows = Vec::new();
    DownloadsUi { button, button_icon, panel, title, clear, clear_text, empty, scroll, list, rows, shown: Vec::new() }
}

pub(super) fn download_row(mtm: MainThreadMarker, index: usize, list: &DimView) -> DownloadRowView {
    let row = NSView::new(mtm);
    let name = label(mtm, "", &font(12.5, false, false), &rgb(TEXT, 1.0));
    let detail = label(mtm, "", &font(10.5, true, false), &rgb(MUTED, 1.0));
    let track = NSView::new(mtm);
    set_bg(&track, &white(0.10));
    set_radius(&track, 1.0);
    let bar = NSView::new(mtm);
    set_bg(&bar, &rgb(ACCENT, 1.0));
    set_radius(&bar, 1.0);
    let (button, icon) = icon_button(mtm, Role::DownloadAction, "xmark", 10.0, &rgb(MUTED, 1.0));
    button.set_arg(index as u32);
    row.addSubview(&name);
    row.addSubview(&detail);
    row.addSubview(&track);
    row.addSubview(&bar);
    row.addSubview(&button);
    list.addSubview(&row);
    DownloadRowView { row, name, detail, track, bar, button, icon }
}

/// Stopped and finished downloads.
type Lists<'a> = (&'a mut Vec<StoppedDownload>, &'a mut Vec<(String, String)>);

/// Whether a download can be started again from its address. (Not one that a
/// page made itself.)
fn startable(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

impl App {
    /// Where what there was of a download is kept while it is resumed.
    fn before(&self, path: &str) -> std::path::PathBuf {
        use std::hash::{Hash, Hasher};
        let mut of = std::hash::DefaultHasher::new();
        self.data_dir.hash(&mut of);
        std::env::temp_dir().join(format!("dim-partial-{:x}", of.finish())).join(std::path::Path::new(path).file_name().unwrap_or_default())
    }

    pub(super) fn load_downloads(&mut self) {
        if let Some(dir) = self.before("x").parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
        let file = match store::load(&self.data_dir.join("downloads.json")) {
            Some(AnyDownloads::Now(file)) => file,
            Some(AnyDownloads::Old(done)) => DownloadsFile { done, stopped: Vec::new() },
            None => DownloadsFile::default(),
        };
        self.downloads = file.done.into_iter().filter(|d| std::path::Path::new(&d.1).exists()).collect();
        // (Up to 0.7.3 one that was paused twice lost its address, and going on
        // would have damaged it. It cannot be saved.)
        let (broken, kept): (Vec<_>, Vec<_>) = file.stopped.into_iter().partition(|s| s.url.is_empty() && s.resume.is_some());
        self.stopped = kept;
        for old in broken {
            self.remove_partial(&old.path);
        }
    }

    /// Save the lists. Running downloads are in there as failed ones, so that
    /// if Dim is killed they can at least be started again.
    pub(super) fn save_downloads(&self) {
        let running = self.downloading.values().filter(|d| !d.private && startable(&d.url));
        let mut stopped: Vec<StoppedDownload> = running.map(|d| StoppedDownload { name: d.name.clone(), url: d.url.clone(), failed: true, path: String::new(), resume: None, size: d.size, refused: false }).collect();
        stopped.sort_by(|a, b| a.name.cmp(&b.name));
        stopped.extend(self.stopped.iter().cloned());
        store::save(self.data_dir.join("downloads.json"), DownloadsFile { done: self.downloads.clone(), stopped });
    }

    /// The downloads the current window shows as running, newest first.
    pub(super) fn running(&self) -> Vec<usize> {
        let mut keys: Vec<usize> = self.downloading.iter().filter(|(_, d)| !d.pausing && if self.w.private { d.private && d.window == self.w.id } else { !d.private }).map(|(k, _)| *k).collect();
        keys.sort_by_key(|k| std::cmp::Reverse(self.downloading[k].started));
        keys
    }

    /// How many are running in all, shown or not.
    pub(super) fn running_count(&self) -> usize {
        self.downloading.values().filter(|d| !d.pausing).count()
    }

    /// Stopped and finished downloads, as the current window shows them.
    pub(super) fn past_downloads(&self) -> (&Vec<StoppedDownload>, &Vec<(String, String)>) {
        if self.w.private { (&self.w.stopped, &self.w.downloads) } else { (&self.stopped, &self.downloads) }
    }

    /// The lists a download belongs in. `None`: its private window is gone,
    /// and nothing remembers it.
    fn lists_for(&mut self, window: isize, private: bool) -> Option<Lists<'_>> {
        if !private {
            return Some((&mut self.stopped, &mut self.downloads));
        }
        std::iter::once(&mut self.w).chain(&mut self.others).find(|w| w.id == window && !w.gone).map(|w| (&mut w.stopped, &mut w.downloads))
    }

    /// Which window a download comes from, and whether that is a private one.
    fn owner(&self, download: &WKDownload) -> (isize, bool) {
        let web = unsafe { download.webView() };
        let holds = |w: &&Win| web.as_ref().is_some_and(|web| w.tabs.iter().any(|t| t.holds(Retained::as_ptr(web) as usize)));
        match std::iter::once(&self.w).chain(&self.others).find(holds) {
            Some(w) => (w.id, w.private),
            // Its tab has closed. When it may have been a private one, it is
            // treated as such.
            None => {
                let kept = web.is_some_and(|web| unsafe { web.configuration().websiteDataStore().isPersistent() });
                (0, self.private_used && !kept)
            }
        }
    }

    /// An address that turned out to be a download is not where its tab is:
    /// it stays on the page before. Else the download would start again
    /// whenever the tab is reloaded or restored.
    fn leave_download_address(&mut self, download: &WKDownload) {
        let Some(web) = (unsafe { download.webView() }) else { return };
        let here = unsafe { web.backForwardList().currentItem() }.and_then(|item| unsafe { item.URL() }.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
        self.each_win(|a| {
            let Some(i) = a.index_of_web(Retained::as_ptr(&web) as usize) else { return };
            let tab = &mut a.w.tabs[i];
            if tab.pending.is_some() || tab.failed.is_some() || tab.internal.is_some() || tab.url == here {
                return;
            }
            tab.url = here.clone();
            if here.is_empty() && i == a.w.active {
                a.show_start_page();
            }
            a.refresh();
        });
    }

    /// Say something in the window a download was started in.
    fn notice_in(&mut self, window: isize, text: &str) {
        self.each_win(|a| {
            if a.w.id == window {
                a.set_notice(text);
            }
        });
    }

    /// The lists changed: save them and show them in every window.
    fn downloads_changed(&mut self) {
        self.save_downloads();
        self.each_win(|a| {
            a.refresh_status();
            a.refresh_downloads();
        });
    }

    pub(super) fn download_event(&mut self, key: usize, state: Download) {
        match state {
            Download::Started(name, path, download, from) => {
                // (A resumed one does not know its address.)
                let (url, resumed, size, refused) = match from {
                    Some(entry) => (entry.url, entry.resume, entry.size, entry.refused),
                    None => (unsafe { download.originalRequest() }.and_then(|r| r.URL()).and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default(), None, 0, false),
                };
                let (window, private) = self.owner(&download);
                // A restart replaces its stopped entry. (A resumed one reuses
                // that entry's partial file, so keep the file.)
                self.forget_stopped(&url, window, private, &path);
                self.leave_download_address(&download);
                let now = Instant::now();
                self.downloading.insert(key, ActiveDownload { name, path, url, download, window, private, pausing: false, started: now, last_bytes: -1, last_at: now, speed: 0.0, resumed, size, refused });
                self.downloads_changed();
                if !self.download_ticking {
                    self.download_ticking = true;
                    self.download_tick();
                }
            }
            Download::Refused(download, name, status) => {
                let (window, _) = self.owner(&download);
                self.leave_download_address(&download);
                self.notice_in(window, &format!("could not download {name}: the server said {status}"));
                self.downloads_changed();
            }
            Download::Finished => {
                let Some(mut d) = self.downloading.remove(&key) else { return };
                let before = self.before(&d.path);
                if d.resumed.is_some() {
                    let came = came_of(length(&d.path), length(&before), d.size);
                    // It may be busy, so what there is stays. But if it has
                    // been asked twice, there may be nothing left to ask for:
                    // all was there, and only its size not known. Then the
                    // next time is from the start.
                    let again = d.size > 0 || !d.refused;
                    let back = came == Resumed::Refused && again && std::fs::rename(&before, &d.path).is_ok();
                    let _ = std::fs::remove_file(&before);
                    if came != Resumed::Whole {
                        self.notice_in(d.window, &format!("the server did not go on with {}", d.name));
                        if !back {
                            d.resumed = None;
                        }
                        d.refused = back;
                        self.stop_entry(d, back.then(Vec::new), true);
                        return self.paused_all();
                    }
                }
                if let Some((_, done)) = self.lists_for(d.window, d.private) {
                    done.retain(|e| e.1 != d.path);
                    done.insert(0, (d.name.clone(), d.path));
                    done.truncate(50);
                }
                self.notice_in(d.window, &format!("✓ {}", d.name));
                self.downloads_changed();
                self.paused_all();
            }
            Download::Failed(resume) => {
                // Also arrives after a pause; `Stopped` sees to that one.
                if self.downloading.get(&key).is_some_and(|d| !d.pausing)
                    && let Some(mut d) = self.downloading.remove(&key) {
                        d.refused = false;
                        self.notice_in(d.window, &format!("download failed: {}", d.name));
                        self.stop_entry(d, resume, true);
                    }
            }
            Download::Stopped(resume) => {
                if let Some(mut d) = self.downloading.remove(&key) {
                    d.refused = false;
                    self.stop_entry(d, resume, false);
                }
                self.paused_all();
            }
        }
    }

    /// Four times a second or so while something is downloading: progress.
    pub(super) fn download_tick(&mut self) {
        if self.downloading.is_empty() {
            self.download_ticking = false;
        } else {
            let when = dispatch2::DispatchTime::NOW.time(400_000_000);
            let _ = dispatch2::DispatchQueue::main().after(when, || dispatch(Event::DownloadTick));
        }
        // Transfer rate, smoothed so it does not jump around.
        for d in self.downloading.values_mut() {
            let (bytes, total) = d.bytes();
            if d.resumed.is_none() && total > 0 {
                d.size = total;
            }
            let dt = d.last_at.elapsed().as_secs_f64();
            if d.last_bytes < 0 {
                // First reading: a resumed download already has bytes, which
                // must not count as speed.
                d.last_bytes = bytes;
                d.last_at = Instant::now();
            } else if dt >= 0.2 {
                let rate = (bytes - d.last_bytes).max(0) as f64 / dt;
                d.speed = if d.speed == 0.0 { rate } else { d.speed * 0.6 + rate * 0.4 };
                d.last_bytes = bytes;
                d.last_at = Instant::now();
            }
        }
        self.each_win(|a| {
            a.refresh_status();
            if a.w.drawer.is(Panel::Downloads) {
                a.show_progress();
            }
        });
    }

    /// Remember a paused or failed download so it can be restarted.
    fn stop_entry(&mut self, d: ActiveDownload, resume: Option<Vec<u8>>, failed: bool) {
        let _ = std::fs::remove_file(self.before(&d.path));
        let size = if d.size > 0 || d.resumed.is_some() { d.size } else { d.bytes().1 };
        // One that was resumed before goes on with what it was first resumed
        // with. With what macOS gives the second time, it would ask for the
        // rest from too far on (by as much as there was the first time), and
        // the file would miss a piece. Where to go on it sees from the file.
        // Paused before the server answered, there may be nothing new at all.
        let encoded = |bytes: Vec<u8>| NSData::with_bytes(&bytes).base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0)).to_string();
        let resume = match d.resumed {
            Some(first) if resume.is_some() || !failed => Some(first),
            _ => resume.map(encoded),
        };
        // Without resume data the partial file is no use to anyone. Nor when
        // nothing is left that could resume it.
        let listed = self.lists_for(d.window, d.private).is_some() && (resume.is_some() || startable(&d.url));
        if resume.is_none() || !listed {
            self.remove_partial(&d.path);
        }
        if listed {
            self.forget_stopped(&d.url, d.window, d.private, &d.path);
            let mut dropped = Vec::new();
            if let Some((stopped, _)) = self.lists_for(d.window, d.private) {
                stopped.insert(0, StoppedDownload { name: d.name, url: d.url, failed, path: d.path, resume, size, refused: d.refused });
                dropped = stopped.split_off(stopped.len().min(20));
            }
            for old in dropped {
                self.remove_partial(&old.path);
            }
        }
        self.downloads_changed();
    }

    /// Drop stopped entries for this address, with their partial files
    /// except the one at `keep`.
    fn forget_stopped(&mut self, url: &str, window: isize, private: bool, keep: &str) {
        let Some((stopped, _)) = self.lists_for(window, private) else { return };
        let (old, rest) = std::mem::take(stopped).into_iter().partition(|s| s.url == url);
        *stopped = rest;
        for old in old {
            if old.path != keep {
                self.remove_partial(&old.path);
            }
        }
    }

    /// Delete what there is of a download that will not go on. Not if a
    /// complete or running one has that file by now.
    pub(super) fn remove_partial(&self, path: &str) {
        let done = |list: &[(String, String)]| list.iter().any(|d| d.1 == path);
        let kept = done(&self.downloads) || std::iter::once(&self.w).chain(&self.others).any(|w| done(&w.downloads)) || self.downloading.values().any(|d| d.path == path);
        if !kept && !path.is_empty() {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_file(self.before(path));
        }
    }

    /// The panel's Clear button: forget all but the running ones.
    pub(super) fn clear_downloads(&mut self) {
        let (id, private) = (self.w.id, self.w.private);
        let Some((stopped, done)) = self.lists_for(id, private) else { return };
        done.clear();
        for old in std::mem::take(stopped) {
            self.remove_partial(&old.path);
        }
        self.downloads_changed();
    }

    pub(super) fn cancel_download(&mut self, key: usize) {
        let Some(d) = self.downloading.get_mut(&key).filter(|d| !d.pausing) else { return };
        d.pausing = true;
        // WebKit hands back what it needs to continue later, if the server
        // supports that.
        let block = RcBlock::new(move |resume: *mut NSData| {
            let data = unsafe { resume.as_ref() }.map(|d| d.to_vec());
            dispatch(Event::Download(key, Download::Stopped(data)));
        });
        unsafe { d.download.cancel(Some(&block)) };
        let (window, text) = (d.window, format!("paused {}", d.name));
        self.notice_in(window, &text);
        self.each_win(|a| a.refresh_downloads());
    }

    /// Before quitting: pause everything. False if there is nothing to wait
    /// for; else `paused` lets Dim quit.
    pub(super) fn pause_all(&mut self) -> bool {
        let keys: Vec<usize> = self.downloading.keys().copied().collect();
        self.quitting = !keys.is_empty();
        for key in keys {
            self.cancel_download(key);
        }
        self.quitting
    }

    fn paused_all(&mut self) {
        if self.downloading.is_empty() {
            self.paused();
        }
    }

    /// `Event::Paused`: quit now, if that is what this was for.
    pub(super) fn paused(&mut self) {
        if std::mem::replace(&mut self.quitting, false) {
            // Not from inside a handler: the last things to be saved need
            // the state.
            after(0.0, || NSApplication::sharedApplication(MainThreadMarker::new().expect("timers run on the main thread")).replyToApplicationShouldTerminate(true));
        }
    }

    /// Continue a stopped download from where it stopped when possible,
    /// otherwise start it again from its address.
    pub(super) fn restart_download(&mut self, i: usize) {
        let (Some(entry), Some(web)) = (self.past_downloads().0.get(i).cloned(), self.page().cloned()) else { return };
        let handler = self.handler.clone();
        let data = entry.resume.as_ref().filter(|_| entry.resumable()).and_then(|b64| NSData::initWithBase64EncodedString_options(NSData::alloc(), &ns(b64), NSDataBase64DecodingOptions(0)));
        if let Some(data) = data {
            // A resumed download keeps its file, so WebKit does not ask
            // where to save it: announce it ourselves. Nor does it tell when
            // the server gives an error, which then takes the file's place.
            let before = self.before(&entry.path);
            let _ = before.parent().map(std::fs::create_dir_all);
            let _ = std::fs::remove_file(&before);
            clone_file(&entry.path, &before);
            let from = entry.clone();
            let block = RcBlock::new(move |download: std::ptr::NonNull<WKDownload>| {
                let download = unsafe { download.as_ref() };
                unsafe { download.setDelegate(Some(ProtocolObject::from_ref(&*handler))) };
                if let Some(keep) = unsafe { Retained::retain(download as *const WKDownload as *mut WKDownload) } {
                    dispatch(Event::Download(download as *const WKDownload as usize, Download::Started(from.name.clone(), from.path.clone(), keep, Some(Box::new(from.clone())))));
                }
            });
            unsafe { web.resumeDownloadFromResumeData_completionHandler(&data, &block) };
            // The entry leaves the list now; its file is still needed.
            let (id, private) = (self.w.id, self.w.private);
            self.forget_stopped(&entry.url, id, private, &entry.path);
            return;
        }
        let Some(url) = NSURL::URLWithString(&ns(&entry.url)) else { return };
        let block = RcBlock::new(move |download: std::ptr::NonNull<WKDownload>| {
            unsafe { download.as_ref().setDelegate(Some(ProtocolObject::from_ref(&*handler))) };
        });
        unsafe { web.startDownloadUsingRequest_completionHandler(&NSURLRequest::requestWithURL(&url), &block) };
    }

    pub(super) fn toggle_downloads(&mut self) {
        self.toggle_drawer(Panel::Downloads);
    }

    /// Color the button, and bring the panel up to date if it is open.
    pub(super) fn refresh_downloads(&mut self) {
        let active = !self.running().is_empty();
        self.w.dl.button_icon.setContentTintColor(Some(&*if active && self.w.ink.tone.is_none() { rgb(ACCENT, 1.0) } else { self.tone(if active { TEXT } else { MUTED }) }));
        if self.w.drawer.is(Panel::Downloads) {
            self.fill_downloads();
        }
    }

    /// Only what changes from moment to moment while a download runs.
    fn show_progress(&self) {
        for (v, row) in self.w.dl.rows.iter().zip(&self.w.dl.shown) {
            if let DownloadRow::Active(key) = row
                && let Some(d) = self.downloading.get(key) {
                    set_text(&v.detail, &d.detail());
                    let mut bar = v.track.frame();
                    bar.size.width = (bar.size.width * d.fraction()).round();
                    v.bar.setFrame(bar);
                }
        }
    }

    /// Fill the downloads panel: running first, then stopped, then finished.
    pub(super) fn fill_downloads(&mut self) {
        let mut shown: Vec<DownloadRow> = self.running().into_iter().map(DownloadRow::Active).collect();
        let (stopped, done) = self.past_downloads();
        let can_clear = !stopped.is_empty() || !done.is_empty();
        shown.extend((0..stopped.len()).map(DownloadRow::Stopped));
        shown.extend((0..done.len()).map(DownloadRow::Done));
        let n = shown.len();
        while self.w.dl.rows.len() < n {
            let row = download_row(self.mtm, self.w.dl.rows.len(), &self.w.dl.list);
            self.w.dl.rows.push(row);
        }
        let head = 34.0;
        let visible = (n.min(DL_ROWS) as f64 * DL_ROW_H).min(self.room() - head - 6.0);
        let h = head + if n == 0 { 56.0 } else { visible + 6.0 };
        self.w.dl.scroll.setHidden(n == 0);
        self.w.dl.scroll.setFrame(rect(0.0, head, DL_W, visible));
        self.w.dl.list.setFrame(rect(0.0, 0.0, DL_W, n as f64 * DL_ROW_H));
        self.size_drawer(NSSize::new(DL_W, h));
        self.w.dl.title.setTextColor(Some(&self.tone(TEXT)));
        self.w.dl.clear_text.setTextColor(Some(&self.tone(MUTED)));
        self.w.dl.empty.setTextColor(Some(&self.tone(FAINT)));
        place(&self.w.dl.title, 14.0, head / 2.0 + 2.0, 160.0);
        self.w.dl.clear.setHidden(!can_clear);
        self.w.dl.clear.setFrame(rect(DL_W - 58.0, 8.0, 46.0, 20.0));
        place(&self.w.dl.clear_text, 0.0, 10.0, 46.0);
        self.w.dl.empty.setHidden(n > 0);
        set_text(&self.w.dl.empty, "You haven’t downloaded anything yet");
        place(&self.w.dl.empty, 0.0, head + 24.0, DL_W);
        let (stopped, done) = self.past_downloads();
        for (i, v) in self.w.dl.rows.iter().enumerate() {
            let Some(target) = shown.get(i) else {
                v.row.setHidden(true);
                continue;
            };
            v.row.setHidden(false);
            // The panel is flipped (top-left origin); rows are plain views,
            // so their own contents are laid out from the bottom.
            v.row.setFrame(rect(0.0, i as f64 * DL_ROW_H, DL_W, DL_ROW_H));
            let (name, detail, fraction, symbol, tip) = match *target {
                DownloadRow::Active(key) => {
                    let d = &self.downloading[&key];
                    (d.name.clone(), d.detail(), Some(d.fraction()), "xmark", "Cancel")
                }
                DownloadRow::Stopped(s) => {
                    let e = &stopped[s];
                    if e.resumable() {
                        let kept = std::fs::metadata(&e.path).map(|m| m.len()).unwrap_or(0);
                        (e.name.clone(), format!("Paused at {}", bytes_text(kept as f64)), None, "play.fill", "Resume")
                    } else {
                        (e.name.clone(), if e.failed { "Failed".to_string() } else { "Cancelled".to_string() }, None, "arrow.clockwise", "Download again")
                    }
                }
                DownloadRow::Done(d) => {
                    let (name, path) = &done[d];
                    let size = std::fs::metadata(path).map(|m| bytes_text(m.len() as f64)).unwrap_or_else(|_| "Moved or deleted".into());
                    (name.clone(), size, None, "magnifyingglass", "Show in Finder")
                }
            };
            set_text(&v.name, &name);
            set_text(&v.detail, &detail);
            v.name.setTextColor(Some(&self.tone(TEXT)));
            v.detail.setTextColor(Some(&self.tone(MUTED)));
            v.icon.setContentTintColor(Some(&self.tone(MUTED)));
            set_bg(&v.track, &self.wash(0.10));
            set_bg(&v.bar, &*if self.w.ink.tone.is_some() { self.tone(TEXT) } else { rgb(ACCENT, 1.0) });
            let text_w = DL_W - 14.0 - 44.0;
            let nh = v.name.fittingSize().height;
            let dh = v.detail.fittingSize().height;
            v.name.setFrame(rect(14.0, DL_ROW_H - 8.0 - nh, text_w, nh));
            v.detail.setFrame(rect(14.0, DL_ROW_H - 8.0 - nh - 2.0 - dh, text_w, dh));
            v.track.setHidden(fraction.is_none());
            v.bar.setHidden(fraction.is_none());
            if let Some(f) = fraction {
                v.track.setFrame(rect(14.0, 4.0, text_w, 2.0));
                v.bar.setFrame(rect(14.0, 4.0, (text_w * f).round(), 2.0));
            }
            v.button.setFrame(rect(DL_W - 38.0, (DL_ROW_H - 24.0) / 2.0, 26.0, 24.0));
            v.icon.setFrame(rect(0.0, 0.0, 26.0, 24.0));
            v.icon.setImage(symbol_image(symbol, 10.5).as_deref());
            v.button.setToolTip(Some(&ns(tip)));
        }
        self.w.dl.shown = shown;
    }

    /// Open a file or folder in the app it belongs to, or point it out in the
    /// Finder. Under test Dim only says so: nothing is to pop up on the screen
    /// of whoever runs the tests.
    pub(super) fn show_outside(&self, path: &std::path::Path, in_finder: bool) {
        if self.test {
            return eprintln!("dim: would show {}", path.display());
        }
        let (ws, path) = (NSWorkspace::sharedWorkspace(), ns(&path.to_string_lossy()));
        if in_finder {
            ws.selectFile_inFileViewerRootedAtPath(Some(&path), ns_string!(""));
        } else {
            ws.openURL(&NSURL::fileURLWithPath(&path));
        }
    }

    pub(super) fn download_action(&mut self, row: usize) {
        match self.w.dl.shown.get(row).copied() {
            Some(DownloadRow::Active(key)) => self.cancel_download(key),
            Some(DownloadRow::Stopped(i)) => self.restart_download(i),
            Some(DownloadRow::Done(i)) => {
                if let Some((_, path)) = self.past_downloads().1.get(i).cloned() {
                    self.show_outside(path.as_ref(), true);
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_version_of_the_list_is_read() {
        let old = serde_json::from_str(r#"[["a.zip","/tmp/a.zip"]]"#).unwrap();
        assert!(matches!(old, AnyDownloads::Old(d) if d.len() == 1));
        let now = serde_json::from_str(r#"{"done":[["a.zip","/tmp/a.zip"]],"stopped":[{"name":"b","url":"https://b.test/","failed":true}],"later":1}"#).unwrap();
        assert!(matches!(now, AnyDownloads::Now(f) if f.done.len() == 1 && f.stopped[0].path.is_empty() && !f.stopped[0].resumable()));
        assert!(serde_json::from_str::<AnyDownloads>("7").is_err());
    }

    #[test]
    fn never_more_than_all_of_it() {
        assert_eq!(sane(5, 10), (5, 10));
        assert_eq!(sane(10, 10), (10, 10));
        assert_eq!(sane(14, 10), (14, 0));
    }

    #[test]
    fn an_error_is_not_the_rest_of_a_file() {
        let mb = 1 << 20;
        assert_eq!(came_of(9 * mb, 4 * mb, 9 * mb), Resumed::Whole);
        assert_eq!(came_of(0, 4 * mb, 9 * mb), Resumed::Refused);
        assert_eq!(came_of(700, 4 * mb, 0), Resumed::Refused);
        assert_eq!(came_of(9 * mb, 4 * mb, 0), Resumed::Whole);
        // Another file by now, or one with a piece missing.
        assert_eq!(came_of(7 * mb, 4 * mb, 9 * mb), Resumed::Other);
        assert_eq!(came_of(700, 300, 900), Resumed::Other);
    }

    #[test]
    fn a_clone_is_a_file_of_its_own() {
        let at = std::env::temp_dir().join(format!("dim-clone-{}", std::process::id()));
        let (one, two) = (at.with_extension("one"), at.with_extension("two"));
        std::fs::write(&one, "what there was").unwrap();
        assert!(clone_file(one.to_str().unwrap(), &two));
        std::fs::write(&one, "").unwrap();
        assert_eq!(std::fs::read_to_string(&two).unwrap(), "what there was");
        assert_eq!((length(&one), length(&two), length(at)), (0, 14, 0));
        let _ = (std::fs::remove_file(one), std::fs::remove_file(two));
    }
}
