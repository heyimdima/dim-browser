//! Dim's UI: one window, a tab strip in the titlebar, Chromium content, a
//! status line, and overlays (command
//! palette, permission prompt) — all native CEF Views driven from Rust.
//!
//! Threading model: every CEF callback runs on the browser-process UI thread
//! and calls [`dispatch`]. Actions are queued and drained one at a time, so
//! callbacks that CEF fires *synchronously* while we're mutating state
//! (layout, focus, close) just enqueue and are handled right after — no
//! re-entrancy, no RefCell panics.

mod control;
mod devtools_ui;
mod palette_ui;
mod prompt;
mod run;
mod sidebar;
mod tabs;
mod views;
mod window;

use crate::{
    commands::Command,
    store::{self, Bookmarks, Config, History},
};
use cef::*;
use std::{
    cell::{Cell, RefCell},
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};

pub use prompt::{PromptCallback, PromptRequest};
use palette_ui::PaletteUi;
use prompt::PromptState;
use tabs::Tab;
use window::Chrome;

/// DIM_DEBUG=1 turns on tracing (read once; env lookups take a lock).
pub fn debug_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DIM_DEBUG").is_some())
}

macro_rules! trace {
    ($($t:tt)*) => {
        if $crate::ui::debug_enabled() {
            eprintln!($($t)*);
        }
    };
}
pub(crate) use trace;

pub enum Action {
    Start,
    WindowCreated(Window),
    MainWindowDestroyed,
    PopupWindowCreated(Window),
    PopupWindowDestroyed(Window),
    BrowserCreated { tab: u32, browser: Browser },
    DevToolsBrowserCreated { tab: u32, browser: Browser },
    DevTools(crate::devtools::Event),
    DevToolsReply { tab: u32, id: i64, json: String },
    DevToolsInspect(u32),
    AfterCreated(i32),
    DoClose(i32),
    BeforeClose(i32),
    Address { browser: i32, url: String },
    Title { browser: i32, title: String },
    Loading { browser: i32, loading: bool, back: bool, forward: bool },
    Progress { browser: i32, progress: f64 },
    PlusHover(bool),
    LoadEnd { browser: i32 },
    LoadError { browser: i32, code: i32, text: String, url: String },
    Crashed { browser: i32, reason: String },
    Status { browser: i32, text: String },
    Favicon { browser: i32, urls: Vec<String> },
    FaviconLoaded { tab: u32, url: String, image: Image },
    Fullscreen { browser: i32, on: bool },
    Console { browser: i32, message: String },
    PageFocused(i32),
    OpenUrl { url: String, foreground: bool },
    ActivateTab(u32),
    CloseTab(u32),
    SleepTab(u32),
    TabHover { tab: u32, close_button: bool, on: bool },
    Command(Command),
    StatusButton(StatusButton),
    PaletteInput,
    PaletteKey { code: i32, modifiers: u32 },
    PaletteActivate(usize),
    FindResult { browser: i32, count: i32, ordinal: i32 },
    Permission(PromptRequest),
    PromptAnswer { allow: bool },
    PromptDismissed(u64),
    InspectAt { browser: i32, x: i32, y: i32 },
    Relayout,
    /// The OS/Chromium theme changed: repaint everything from scratch.
    Repaint,
    NoticeExpired(u64),
    UpdateChecked { outcome: crate::update::Outcome, manual: bool },
    Download { name: String, path: String, state: DownloadState },
    Control { req: String, reply: mpsc::Sender<String> },
    Quit,
    ForceQuit,
    ExitFullscreen,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Progress(i32),
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusButton {
    Back,
    Forward,
    ReloadOrStop,
    Address,
    Palette,
}

thread_local! {
    static QUEUE: RefCell<VecDeque<Action>> = const { RefCell::new(VecDeque::new()) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static STATE: RefCell<Option<Dim>> = const { RefCell::new(None) };
    /// Browsers hosted inside the main window (tabs). Read
    /// synchronously from DoClose and the key handler.
    static EMBEDDED: RefCell<HashSet<i32>> = RefCell::new(HashSet::new());
    static ALLOW_CLOSE: Cell<bool> = const { Cell::new(false) };
    static PROMPT_ACTIVE: Cell<bool> = const { Cell::new(false) };
    /// Whether ↩ answers the showing prompt (not for certificate errors).
    static PROMPT_ENTER: Cell<bool> = const { Cell::new(true) };
    static PAGE_FULLSCREEN: Cell<bool> = const { Cell::new(false) };
    /// Last draggable regions set on the window (for dimctl state).
    pub(super) static DRAG_REGIONS: RefCell<Vec<(i32, i32, i32, i32, i32)>> = const { RefCell::new(Vec::new()) };
}

pub fn dispatch(action: Action) {
    QUEUE.with(|q| q.borrow_mut().push_back(action));
    if BUSY.get() {
        return;
    }
    BUSY.set(true);
    while let Some(a) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let dim = s.get_or_insert_with(Dim::new);
            dim.handle(a);
        });
    }
    BUSY.set(false);
}

wrap_task! {
    struct NoticeTimer {
        seq: u64,
    }

    impl Task {
        fn execute(&self) {
            dispatch(Action::NoticeExpired(self.seq));
        }
    }
}

wrap_task! {
    struct RepaintTimer;

    impl Task {
        fn execute(&self) {
            dispatch(Action::Repaint);
        }
    }
}

/// Chromium applies its theme to new views asynchronously, resetting
/// button backgrounds set while building; repaint once it has settled.
pub(super) fn schedule_repaint() {
    post_delayed_task(ThreadId::UI, Some(&mut RepaintTimer::new()), 250);
}

wrap_task! {
    struct TickTimer;

    impl Task {
        fn execute(&self) {
            dispatch(Action::Tick);
        }
    }
}

/// Housekeeping interval: session autosave + idle-tab check.
const TICK_MS: i64 = 20_000;
/// Console lines kept for `dimctl console`.
const CONSOLE_MAX: usize = 200;
/// Printed by the idle probe when a background tab is safe to sleep.
pub(super) const IDLE_MARK: &str = "__dim_idle__";

pub(super) fn schedule_tick() {
    post_delayed_task(ThreadId::UI, Some(&mut TickTimer::new()), TICK_MS);
}

thread_local! {
    static RELAYOUT_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Ask for a relayout. Many views report layout changes at once (every tab
/// on a resize); they collapse into a single pass.
pub(super) fn request_relayout() {
    if !RELAYOUT_PENDING.replace(true) {
        dispatch(Action::Relayout);
    }
}

wrap_task! {
    struct QuitWatchdog;

    impl Task {
        fn execute(&self) {
            dispatch(Action::ForceQuit);
        }
    }
}

thread_local! {
    static DEFERRED: RefCell<VecDeque<Action>> = const { RefCell::new(VecDeque::new()) };
}

wrap_task! {
    struct DeferTask;

    impl Task {
        fn execute(&self) {
            while let Some(a) = DEFERRED.with(|d| d.borrow_mut().pop_front()) {
                dispatch(a);
            }
        }
    }
}

/// Dispatch on the next turn of the UI loop.
///
/// RULE: any action that can destroy a view or browser must be deferred
/// when it originates from a callback of that same view/browser (a tab's ×
/// button, a key event or console message from the page, DoClose). `dispatch`
/// runs synchronously inside the CEF callback, and destroying an object
/// while CEF is still inside its callback is a use-after-free.
pub fn dispatch_later(action: Action) {
    DEFERRED.with(|d| d.borrow_mut().push_back(action));
    post_task(ThreadId::UI, Some(&mut DeferTask::new()));
}

thread_local! {
    static LAST_SHORTCUT: Cell<Option<(Command, std::time::Instant)>> = const { Cell::new(None) };
}

/// Run a command triggered by a key or menu item. One keypress can reach
/// both Dim's key handler and the native menu's key equivalent; run it once.
pub fn shortcut_command(cmd: Command) {
    let now = std::time::Instant::now();
    if let Some((last, at)) = LAST_SHORTCUT.get() {
        if last == cmd && now.duration_since(at) < std::time::Duration::from_millis(60) {
            return;
        }
    }
    LAST_SHORTCUT.set(Some((cmd, now)));
    // Keys arrive inside the focused page's event handling; ⌘W must not
    // destroy that page until CEF has returned.
    dispatch_later(Action::Command(cmd));
}

pub fn is_embedded_browser(id: i32) -> bool {
    EMBEDDED.with(|t| t.borrow().contains(&id))
}

pub fn prompt_active() -> bool {
    PROMPT_ACTIVE.get()
}

pub fn prompt_enter_ok() -> bool {
    PROMPT_ENTER.get()
}

/// A page (video, slides) is fullscreen: Esc should leave it.
pub fn page_fullscreen() -> bool {
    PAGE_FULLSCREEN.get()
}

fn cs(s: &str) -> CefString {
    CefString::from(s)
}

fn us(s: &CefStringUserfree) -> String {
    CefString::from(s).to_string()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Profile preferences Dim needs to differ from Chrome's defaults.
fn apply_preferences() {
    // Chromium silently upgrades http:// to https://, but the fallback for
    // http-only sites lives in Chrome's UI layer; without it they fail with
    // ERR_BLOCKED_BY_CLIENT. Load them as typed — the status line flags them
    // "not secure". (Same switch as Chrome's HttpsUpgradesEnabled policy.)
    let Some(ctx) = request_context_get_global_context() else { return };
    let prefs: [(&str, bool); 3] = [
        ("https_upgrades.policy.upgrades_enabled", false),
        ("https_only_mode_enabled", false),
        ("https_only_mode_auto_enabled", false),
    ];
    for (name, on) in prefs {
        let Some(mut v) = value_create() else { continue };
        v.set_bool(on as i32);
        // A non-empty error string: the cef crate passes an empty one as NULL.
        let mut error = CefString::from(" ");
        if ctx.set_preference(Some(&cs(name)), Some(&mut v), Some(&mut error)) == 0 {
            eprintln!("dim: could not set {name}: {error}");
        }
    }
}

pub struct Dim {
    data_dir: PathBuf,
    config: Config,
    history: History,
    bookmarks: Bookmarks,
    /// Finished downloads this session: (file name, full path), newest first.
    downloads: Vec<(String, String)>,
    window: Option<Window>,
    chrome: Option<Chrome>,
    palette: Option<PaletteUi>,
    prompts: PromptState,
    tabs: Vec<Tab>,
    active: Option<u32>,
    /// Most-recently-used tab ids, most recent first.
    mru: Vec<u32>,
    next_id: u32,
    recently_closed: Vec<String>,
    /// (active tab, last tab opened in the background from it).
    last_bg_open: Option<(u32, u32)>,
    popups: Vec<Window>,
    live_browsers: HashSet<i32>,
    quitting: bool,
    quit_posted: bool,
    window_gone: bool,
    fullscreen: bool,
    /// Link hover text / transient notices shown in the status line.
    hover: String,
    notice: String,
    notice_seq: u64,
    find: Option<(i32, i32)>,
    console: VecDeque<String>,
    /// Tabs changed since the session was last written.
    session_dirty: bool,
    /// A newer released version, once the update check found one.
    update: Option<String>,
    /// Site icons by origin, ready to show the instant a tab lands there.
    favicons: std::collections::HashMap<String, Image>,
    /// How long a background tab must sit untouched before it may sleep.
    sleep_after: std::time::Duration,
}

impl Dim {
    fn new() -> Self {
        let data_dir = store::data_dir();
        let config = Config::load(&data_dir);
        crate::omnibox::set_search_url(&config.search_url);
        Self {
            sleep_after: std::time::Duration::from_secs(config.sleep_after_minutes * 60),
            config,
            history: History::load(&data_dir),
            bookmarks: Bookmarks::load(&data_dir),
            downloads: Vec::new(),
            data_dir,
            window: None,
            chrome: None,
            palette: None,
            prompts: PromptState::default(),
            tabs: Vec::new(),
            active: None,
            mru: Vec::new(),
            next_id: 1,
            recently_closed: Vec::new(),
            last_bg_open: None,
            popups: Vec::new(),
            live_browsers: HashSet::new(),
            quitting: false,
            quit_posted: false,
            window_gone: false,
            fullscreen: false,
            hover: String::new(),
            notice: String::new(),
            notice_seq: 0,
            find: None,
            console: VecDeque::new(),
            session_dirty: false,
            update: None,
            favicons: std::collections::HashMap::new(),
        }
    }

    fn handle(&mut self, action: Action) {
        match action {
            Action::Start => {
                apply_preferences();
                window_create_top_level(Some(&mut views::MainWindowDelegate::new()));
            }
            Action::WindowCreated(w) => self.build_window(w),
            Action::MainWindowDestroyed => {
                self.window_gone = true;
                self.window = None;
                self.palette = None;
                self.prompts.ui = None;
                self.chrome = None;
                self.quitting = true;
                self.finish_quit_if_ready();
            }
            Action::PopupWindowCreated(w) => self.popups.push(w),
            Action::PopupWindowDestroyed(w) => {
                self.popups.retain(|p| p.is_same(Some(&mut View::from(&w))) == 0);
            }
            Action::BrowserCreated { tab, browser } => self.on_browser_created(tab, browser),
            Action::DevToolsBrowserCreated { tab, browser } => {
                if let Some(t) = self.tab_mut(tab) {
                    t.devtools_browser = Some(browser);
                }
            }
            Action::DevTools(e) => self.on_devtools_event(e),
            Action::DevToolsReply { tab, id, json } => self.on_devtools_reply(tab, id, &json),
            Action::DevToolsInspect(tab) => self.inspect_pending(tab),
            Action::AfterCreated(bid) => {
                self.live_browsers.insert(bid);
            }
            Action::DoClose(bid) => self.on_do_close(bid),
            Action::BeforeClose(bid) => {
                EMBEDDED.with(|t| t.borrow_mut().remove(&bid));
                self.live_browsers.remove(&bid);
                // Force-closes skip DoClose, so make sure nothing still holds it.
                self.on_do_close(bid);
                self.finish_quit_if_ready();
            }
            Action::Address { browser, url } => {
                if let Some(t) = self.tab_by_browser_mut(browser) {
                    // Chromium's error document keeps the failed URL.
                    if t.load_error.as_ref().is_some_and(|e| e.2 != url) {
                        t.load_error = None;
                    }
                    t.url = url;
                    let id = t.id;
                    self.session_dirty = true;
                    self.sync_favicon(id);
                    self.refresh_tab(id);
                }
            }
            Action::Title { browser, title } => {
                if let Some(t) = self.tab_by_browser_mut(browser) {
                    t.title = title.clone();
                    let (id, url) = (t.id, t.url.clone());
                    self.history.set_title(&url, &title);
                    self.refresh_tab(id);
                }
            }
            Action::Loading { browser, loading, back, forward } => {
                if let Some(t) = self.tab_by_browser_mut(browser) {
                    if loading && !t.loading {
                        // New page load: restart the timer.
                        t.load_started = Some(std::time::Instant::now());
                        t.load_ms = None;
                    } else if !loading && t.loading {
                        t.load_ms = t.load_started.map(|s| s.elapsed().as_millis() as u64);
                    }
                    t.loading = loading;
                    t.can_back = back;
                    t.can_forward = forward;
                    let id = t.id;
                    self.refresh_tab(id);
                }
            }
            Action::Progress { browser, progress } => {
                if let Some(t) = self.tab_by_browser_mut(browser) {
                    t.progress = progress;
                    if Some(t.id) == self.active {
                        self.refresh_progress();
                        self.refresh_status();
                    }
                }
            }
            Action::PlusHover(on) => {
                if let Some(c) = &self.chrome {
                    c.set_plus_hover(on);
                }
            }
            Action::LoadEnd { browser } => {
                if self.is_devtools_browser(browser) {
                    self.on_devtools_loaded(browser);
                } else {
                    self.on_load_end(browser);
                }
            }
            Action::LoadError { browser, code, text, url } => {
                if let Some(t) = self.tab_by_browser_mut(browser) {
                    t.load_error = Some((code, text, url));
                }
            }
            Action::Crashed { browser, reason } => {
                if let Some(t) = self.tab_by_browser_mut(browser) {
                    t.loading = false;
                    t.load_error = Some((0, format!("page crashed: {reason}  ·  ⌘R to reload"), t.url.clone()));
                    let id = t.id;
                    t.look.replace(None);
                    self.refresh_tab(id);
                }
            }
            Action::Status { browser, text } => {
                if self.active_tab().and_then(|t| t.browser_id()) == Some(browser) {
                    self.hover = text;
                    self.refresh_status();
                }
            }
            Action::Favicon { browser, urls } => self.load_favicon(browser, urls),
            Action::FaviconLoaded { tab, url, image } => self.set_favicon(tab, &url, image),
            Action::Fullscreen { browser, on } => {
                if self.active_tab().and_then(|t| t.browser_id()) == Some(browser) {
                    self.set_fullscreen(on);
                }
            }
            Action::Console { browser, message } => {
                let line = if self.is_devtools_browser(browser) {
                    (!self.on_devtools_console(&message)).then(|| format!("[devtools] {message}"))
                } else if self.active_tab().and_then(|t| t.browser_id()) == Some(browser) {
                    Some(message)
                } else {
                    // A background tab answered the idle probe: safe to sleep.
                    if message == IDLE_MARK {
                        let idle = self
                            .tab_by_browser(browser)
                            .filter(|t| t.last_active.elapsed() >= self.sleep_after)
                            .map(|t| t.id);
                        if let Some(id) = idle {
                            // Not here: we're inside that page's own callback.
                            dispatch_later(Action::SleepTab(id));
                        }
                    }
                    None
                };
                if let Some(line) = line {
                    self.console.push_back(line);
                    while self.console.len() > CONSOLE_MAX {
                        self.console.pop_front();
                    }
                }
            }
            Action::PageFocused(bid) => self.on_page_focused(bid),
            Action::OpenUrl { url, foreground } => {
                if !self.quitting && !url.is_empty() {
                    self.open_tab(url, foreground);
                }
            }
            Action::ActivateTab(id) => self.activate(id),
            Action::CloseTab(id) => self.close_tab(id),
            Action::SleepTab(id) => self.sleep_tab(id),
            Action::TabHover { tab, close_button, on } => self.tab_hover(tab, close_button, on),
            Action::Command(c) => {
                trace!("[dim] command {c:?}");
                self.run(c);
            }
            Action::StatusButton(b) => self.status_button(b),
            Action::PaletteInput => self.palette_input(),
            Action::PaletteKey { code, modifiers } => self.palette_key(code, modifiers),
            Action::PaletteActivate(i) => self.palette_activate(i, 0),
            Action::FindResult { browser, count, ordinal } => {
                if self.active_tab().and_then(|t| t.browser_id()) == Some(browser) {
                    self.find = Some((ordinal, count));
                    self.refresh_find_hint();
                }
            }
            Action::Permission(req) => self.enqueue_prompt(req),
            Action::PromptAnswer { allow } => self.answer_prompt(allow),
            Action::PromptDismissed(id) => self.dismiss_prompt(id),
            Action::InspectAt { browser, x, y } => {
                if let Some(id) = self.tab_by_browser(browser).map(|t| t.id) {
                    self.activate(id);
                    self.open_devtools(id, Some(Point { x, y }));
                }
            }
            Action::Relayout => {
                RELAYOUT_PENDING.set(false);
                self.relayout();
            }
            Action::Repaint => self.repaint_all(),
            Action::Download { name, path, state } => {
                let folder = path.rsplit('/').nth(1).unwrap_or("Downloads").to_string();
                match state {
                    DownloadState::Progress(pct) => self.set_notice(format!("Downloading {name}  {pct}%")),
                    DownloadState::Failed => self.set_notice(format!("Download failed: {name}")),
                    DownloadState::Done => {
                        // Newest first; findable from the palette.
                        self.downloads.retain(|(_, p)| *p != path);
                        self.downloads.insert(0, (name.clone(), path));
                        self.downloads.truncate(50);
                        self.set_notice(format!("Downloaded {name} → {folder}"));
                    }
                }
            }
            Action::UpdateChecked { outcome, manual } => {
                use crate::update::{Outcome, VERSION};
                match outcome {
                    Outcome::Newer(v) => {
                        self.set_notice(format!("Dim {v} is available — ⌘K → “Check for Updates” to get it"));
                        self.update = Some(v);
                    }
                    Outcome::UpToDate if manual => self.set_notice(format!("Dim {VERSION} is up to date")),
                    Outcome::Failed if manual => self.set_notice("couldn't check for updates"),
                    _ => {}
                }
                self.refresh_status();
            }
            Action::NoticeExpired(seq) => {
                if seq == self.notice_seq {
                    self.notice.clear();
                    self.refresh_status();
                }
            }
            Action::Control { req, reply } => {
                let out = self.control(&req);
                let _ = reply.send(out);
            }
            Action::Quit => self.quit(),
            Action::ForceQuit => self.force_quit(),
            Action::ExitFullscreen => {
                if let Some(h) = self.active_host() {
                    h.exit_fullscreen(1);
                }
                self.set_fullscreen(false);
            }
            Action::Tick => {
                if !self.quitting {
                    // Crash safety: the session on disk is never more than
                    // one tick behind.
                    if std::mem::take(&mut self.session_dirty) {
                        self.save_session();
                    }
                    if !self.sleep_after.is_zero() {
                        self.sleep_idle_tabs(self.sleep_after, true);
                    }
                    schedule_tick();
                }
            }
        }
    }

    // -- lookup ---------------------------------------------------------------

    fn tab(&self, id: u32) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn tab_by_browser(&self, bid: i32) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.browser_id() == Some(bid))
    }

    fn tab_by_browser_mut(&mut self, bid: i32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.browser_id() == Some(bid))
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.tab(id))
    }

    fn active_browser(&self) -> Option<Browser> {
        self.active_tab().and_then(|t| t.browser.clone())
    }

    fn active_host(&self) -> Option<BrowserHost> {
        self.active_browser().and_then(|b| b.host())
    }

    fn palette_open(&self) -> bool {
        self.palette.as_ref().is_some_and(|p| p.open)
    }


    /// A fresh start page listing the most relevant recent sites.
    fn start_url(&self) -> String {
        let t = now();
        let mut v: Vec<&crate::store::Visit> = self.history.entries().iter().collect();
        v.sort_by(|a, b| b.rank(t).total_cmp(&a.rank(t)));
        let recent: Vec<(String, String)> = v.into_iter().take(9).map(|e| (e.title.clone(), e.url.clone())).collect();
        let marks: Vec<(String, String)> =
            self.bookmarks.items().iter().take(12).map(|b| (b.title.clone(), b.url.clone())).collect();
        views::start_page_url(&recent, &marks)
    }

    /// Forget what's on screen and redraw (theme changes reset view colors).
    fn repaint_all(&mut self) {
        for t in &self.tabs {
            t.look.replace(None);
        }
        if let Some(c) = &self.chrome {
            c.invalidate();
            c.paint_static();
        }
        self.refresh_all_tabs();
        self.refresh_status();
        self.refresh_progress();
        self.refresh_devtools_pane();
    }

    /// Show a transient message in the status line; it fades after a few
    /// seconds unless replaced.
    fn set_notice(&mut self, text: impl Into<String>) {
        self.notice = text.into();
        self.notice_seq += 1;
        let mut task = NoticeTimer::new(self.notice_seq);
        post_delayed_task(ThreadId::UI, Some(&mut task), 4000);
        self.refresh_status();
    }

    // -- shutdown -------------------------------------------------------------

    fn quit(&mut self) {
        trace!("[dim] quit requested (quitting={})", self.quitting);
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.save_session();
        self.history.save();
        self.close_palette(false);
        self.prompts.deny_all();
        for w in self.popups.clone() {
            w.close();
        }
        let ids: Vec<u32> = self.tabs.iter().map(|t| t.id).collect();
        for id in ids {
            self.detach_tab(id);
        }
        // Safety net: never leave a zombie window if a browser won't die.
        let mut task = QuitWatchdog::new();
        post_delayed_task(ThreadId::UI, Some(&mut task), 4000);
        self.finish_quit_if_ready();
    }

    fn force_quit(&mut self) {
        if self.quit_posted {
            return;
        }
        eprintln!("dim: {} browser(s) did not close in time; quitting anyway", self.live_browsers.len());
        self.live_browsers.clear();
        self.finish_quit_if_ready();
        if !self.quit_posted {
            self.window_gone = true;
            self.window = None;
            self.finish_quit_if_ready();
        }
    }

    fn finish_quit_if_ready(&mut self) {
        if !self.quitting {
            return;
        }
        trace!(
            "[dim] finish? tabs={} live={} gone={}",
            self.tabs.len(),
            self.live_browsers.len(),
            self.window_gone
        );
        if !self.tabs.is_empty() || !self.live_browsers.is_empty() {
            return;
        }
        if let Some(w) = self.window.take() {
            ALLOW_CLOSE.set(true);
            w.close();
        } else if self.window_gone && !self.quit_posted {
            self.quit_posted = true;
            crate::control::remove_socket();
            quit_message_loop();
        }
    }
}
