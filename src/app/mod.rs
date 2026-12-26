//! Dim's state, and the events that change it. Everything runs on the main
//! thread; callbacks become `Event`s that are handled one at a time.
//!
//! `App` and its windows are defined here; what they do is in the modules
//! below, each an `impl App` of its own.

use crate::commands::{Command, PaletteMode};
use crate::handler::{Handler, leaves_extension};
use crate::palette::{self, Item, Sources, TabInfo};
use crate::store::{self, Config, History, Session};
use crate::views::*;
use crate::ext::{ExtTab, ExtWindow};
use crate::settings::{self, SettingsUi};
use crate::{blocker, control, ext, glide, menu, omnibox, pages, perms, updater};
use block2::RcBlock;
use objc2_quartz_core::CAMediaTiming;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod actions;
mod blocking;
mod downloads;
mod drawer;
mod extensions;
mod folders;
mod held;
mod icons;
mod ink_store;
mod ink_ui;
mod internal;
mod layout;
mod marks;
mod motion;
mod naming;
mod navigation;
mod palette_ui;
mod pour;
mod preferences;
mod session;
mod site_data;
mod sides;
mod space_panel;
mod spaces;
mod split;
mod steady;
mod tabs;
mod testing;
mod unsaved;
mod window;

use ink_ui::{Ink, InkDef, InkSession, InkUi};
use window::*;
use session::*;
use navigation::Nav;
use tabs::*;
use motion::*;
use naming::Named;
use extensions::*;
use downloads::*;
use palette_ui::*;
use drawer::{Drawer, Panel};
use space_panel::SpacePanel;
use spaces::*;
use split::{DropPlace, Half, Split, rest_now};
use held::Held;
use marks::Marks;
use actions::swap_with;
use folders::*;
pub use downloads::download_target;
pub use naming::NAMING;
pub use navigation::{cert_accepted_for, cert_allowed, own_page_expected, page_host};
pub use spaces::pick;
pub use unsaved::Leaving;
pub use tabs::{bring_to_front, extension_tab, popup_tab, private_window};
pub use window::{addresses, should_close, should_quit, shutdown, start};

// Look.
const BG: u32 = 0x0D0F12;
/// The same where pages are light.
const BG_LIGHT: u32 = 0xF7F7F9;
const TEXT: u32 = 0xE3E7ED;
const MUTED: u32 = 0x8F98A8;
const FAINT: u32 = 0x5B6474;
const ACCENT: u32 = 0x74A7FF;
const WARN: u32 = 0xF0C674;
/// The bar at the bottom is as high as the title bar at the top, and both are
/// four times the margin at the sides.
const STATUS_H: f64 = 4.0 * PAGE_GAP;
const PILL_H: f64 = 26.0;
/// Space above and below each row at the top: spaces, tabs, then the page.
const BAR_GAP: f64 = 6.0;
/// The row of tabs with the gap below it.
const TAB_H: f64 = PILL_H + BAR_GAP;
/// The page is a rounded card with this much window showing around it.
const PAGE_GAP: f64 = 8.0;
/// The window's own corners (about 16) less the margin, so the curves nest.
const PAGE_RADIUS: f64 = 8.0;
const SIDE_ROW_H: f64 = 30.0;
const SIDEBAR_W: i32 = 280;
/// How dark the frosted chrome is (0 = clear glass, 1 = solid).
const CHROME_TINT: f64 = 0.62;

#[derive(Clone, Copy, PartialEq)]
enum RowTarget {
    Folder(u32),
    Tab(u32),
}

const TAB_MAX_W: f64 = 220.0;

pub enum Key {
    Enter(bool),
    Escape,
    Up,
    Down,
}

pub enum Download {
    /// (file name, full path, the download itself, and if it was resumed the
    /// entry it had while it was paused)
    Started(String, String, Retained<WKDownload>, Option<Box<downloads::StoppedDownload>>),
    Finished,
    /// The server had an error to give instead of the file (its name, and
    /// what the server said).
    Refused(Retained<WKDownload>, String, isize),
    /// With what WebKit needs to continue it later, when it offers that.
    Failed(Option<Vec<u8>>),
    /// Pausing it finished, with the same.
    Stopped(Option<Vec<u8>>),
}

pub enum Event {
    Download(usize, Download),
    Context(Role, u32),
    /// How many times the find text occurs on the page (text, count).
    FindCount(String, usize),
    /// Refresh the progress readout while downloads run.
    DownloadTick,
    /// Painting a space's ink.
    Ink(Ink),
    /// The accessibility settings for the display changed.
    Sight,
    /// A tab is being dragged: pointer in window coordinates.
    TabDrag { id: u32, x: f64, y: f64, done: bool },
    /// Sidebar resize: pointer x in the window, and whether the drag ended.
    Drag(f64, bool),
    /// The same for the gap between two pages.
    SplitDrag(f64, bool),
    Scroll { dx: f64, began: bool, gesture: bool, momentum: bool },
    /// An item of the Spaces menu or a right-click menu: what it does, and
    /// what it is about (see `pick`).
    SpaceMenu { code: isize, id: u32, arg: isize },
    /// The compiled block list is ready (None: compile failed): of the
    /// built-in hosts, and of the user's own.
    Rules(Option<Retained<WKContentRuleList>>),
    OwnRules(Option<Retained<WKContentRuleList>>),
    Blocked(usize),
    /// An extension asked to show or close a tab (tab id).
    /// An extension sends a sleeping tab somewhere.
    ExtLoad(u32, String),
    ExtActivate(u32),
    ExtClose(u32),
    /// Whether an updated extension (its path) may have more access.
    ExtAnswer { path: String, more: Access, yes: bool },
    ExtPopup(Retained<WKWebExtensionAction>, Retained<WKWebExtensionContext>),
    /// A web extension was read from disk (or failed to).
    ExtensionRead { path: String, safari: bool, ask: bool, result: Result<Retained<WKWebExtension>, String> },
    SafariExtensions(Vec<String>),
    ExtMenu(isize),
    /// The background conversion of the full filter lists finished.
    FullBuilt(blocker::Built),
    /// One full-list chunk came back from WebKit (found or compiled).
    FullRule { id: String, list: Option<Retained<WKContentRuleList>>, rules: usize, fresh: bool },
    ToggleBlocker,
    /// Time to see whether the filter lists are old.
    LookAtLists,
    /// The Mac woke up.
    Woke,
    /// A `dim://` link was followed on one of Dim's own pages: the page's
    /// address, the link, and whether it was a click rather than a script.
    Internal { web: usize, page: String, link: String, clicked: bool },
    /// A page's source arrived (address, markup): show it in a tab.
    Source(String, String),
    /// Website data was cleared: what to say, and the tab to reload.
    DataCleared(String, Option<u32>),
    /// A browser window became the one the user is in.
    Focused,
    /// A browser window is closing.
    WindowClosing,
    /// File → New Window / New Private Window.
    NewWindow(bool),
    /// A Settings control changed (its tag).
    Setting(isize),
    /// A site permission was remembered: refresh the Settings list.
    PermissionsChanged,
    /// The top bar was double-clicked.
    TitleDoubleClick,
    /// Sparkle found a newer release (its version).
    Update(Option<String>),
    MakeDefault,
    /// Dim came to the front, or another app did.
    Active,
    Inactive,
    /// Its icon in the Dock was clicked while no window was open.
    Reopen,
    /// Something changed a moment ago: write it down.
    Save,
    /// Quitting: the downloads were paused, or took too long.
    Paused,
    Click(Role, u32),
    Middle(Role, u32),
    Hover(Role, u32, bool),
    /// The mouse went down in the window with this number, at this point.
    Pressed(isize, NSPoint),
    CloseDrawer,
    /// The slider in a space's panel is here; whether it was let go.
    Opacity(f64, bool),
    /// A web view's title, URL, progress or loading state changed (tab id).
    Web(u32),
    /// A navigation began, or its page took the place of the last one (web
    /// view, navigation).
    NavStarted(usize, usize),
    NavCommitted(usize, usize),
    Finished(usize),
    /// A page did not load. `leaf` is the certificate it came with.
    Failed { web: usize, nav: usize, url: String, message: String, code: i64, leaf: Option<crate::handler::Leaf> },
    Crashed(usize),
    /// The user chose not to leave a page after all.
    Stayed(usize),
    /// A page wanted a new tab (its address) without the user doing anything.
    PopupBlocked(usize, String),
    Closed(usize),
    /// The user clicked or typed in a page.
    Touched(usize),
    /// Which tabs have something unsaved, of what is about to be closed; and
    /// that it may be.
    Unsaved(Leaving, Vec<u32>),
    Leave(Leaving),
    /// What a page asked for did not come up in it: it went to another app.
    LeftEmpty(usize),
    /// And there is nothing else in it.
    Emptied(usize),
    Layout,
    /// What was seen to leave is out of sight: the palette; the page (its web
    /// view) that was there before; what a drop was falling on.
    PaletteGone,
    PageGone(usize),
    /// The fade that was to last until then at most is over.
    Faded(Instant),
    /// Something is drawn in a page (its web view) by now; or it took too long.
    Drawn(usize),
    NotDrawn(usize),
    /// A page (its web view) is awake and can be put into the window.
    PageReady(usize),
    Poured,
    PaletteText,
    /// A folder's or space's name is being typed in place, or that is over
    /// (the field's tag, and whether to keep what was typed).
    NameText,
    NameDone(isize, bool),
    PaletteKey(Key),
    Cmd(Command),
    Open { url: String, background: bool },
    /// A link on a page was opened in a new tab.
    OpenFrom { web: usize, url: String, background: bool },
    IconUrl(u32, String),
    Icon(String, Vec<u8>),
    ClearNotice(u64),
    /// Something an extension wants to say.
    Notice(String),
    /// Another browser's 1Password extension, if there is one.
    /// Can 1Password's extension for its Mac app be offered?
    BridgeFound(bool),
    /// It was downloaded, for adding.
    BridgeFetched(Result<(), String>),
    /// Its background started, or did not.
    BridgeRan(bool),
    Control(String, Sender<String>),
}

struct TabView {
    pill: Retained<DimView>,
    icon: Retained<NSImageView>,
    title: Retained<NSTextField>,
    hint: Retained<NSTextField>,
    close: Retained<DimView>,
    close_icon: Retained<NSImageView>,
    /// The speaker, while its page makes sound or is muted.
    sound: Retained<DimView>,
    sound_icon: Retained<NSImageView>,
    /// The ring of a page that loads, and the bars of one that is heard.
    marks: Marks,
    /// What it was last painted as.
    look: RefCell<Option<TabLook>>,
}

/// All that decides how a tab looks.
#[derive(PartialEq)]
struct TabLook {
    title: String,
    active: bool,
    hover: bool,
    /// Too narrow for more than its icon.
    compact: bool,
    half: Option<Half>,
    sound: Sound,
    /// Its bars move: they do while Dim is the app in front.
    lively: bool,
    icon: usize,
    tone: Option<bool>,
    hue: [f64; 2],
}

/// What is heard of a tab.
#[derive(Clone, Copy, PartialEq)]
enum Sound {
    None,
    On,
    Muted,
}

struct Tab {
    id: u32,
    /// Its web view. A sleeping tab has none, and so costs next to nothing;
    /// the one on screen always has (`wake`).
    web: Option<Retained<WKWebView>>,
    title: String,
    url: String,
    loading: bool,
    progress: f64,
    started: Option<Instant>,
    load_ms: Option<u128>,
    icon_url: String,
    /// A restored tab that has not been loaded yet.
    pending: Option<String>,
    /// The address that failed, while its error page is showing.
    failed: Option<String>,
    /// Showing one of Dim's own pages ("history"), whose `dim://` links
    /// are honoured.
    internal: Option<&'static str>,
    nav: Nav,
    /// Its page is see-through.
    clear: bool,
    /// There has been something to see in its web view.
    drawn: bool,
    /// What its start page was last told of the ink behind it.
    told: &'static str,
    /// Its page is asked to be light, not dark.
    light: bool,
    zoom: f64,
    /// Its page is making sound; and it was told to keep quiet, which lasts as
    /// long as the tab.
    playing: bool,
    muted: bool,
    /// Requests the blocker stopped on the current page.
    blocked: u32,
    /// Index of the space this tab belongs to.
    space: usize,
    /// The folder keeping this tab, and the address it returns to.
    folder: Option<u32>,
    home: Option<String>,
    home_title: Option<String>,
    /// This tab as extensions see it.
    ext: Retained<ExtTab>,
    view: TabView,
}

/// One browser window: its chrome and everything that belongs to it.
pub struct Win {
    /// The window's number, which events carry to say where they came from.
    id: isize,
    /// Where this window's tabs and spaces are saved (none for private).
    dir: Option<std::path::PathBuf>,
    /// A private window: nothing is saved and its site data is forgotten.
    private: bool,
    /// A private window's site data, shared by its tabs and gone with it.
    store: std::cell::OnceCell<Retained<WKWebsiteDataStore>>,
    /// This window as extensions see it.
    ext_win: Retained<ExtWindow>,
    window: Retained<NSWindow>,
    /// Which of the two cards show the window behind them, not a page's own
    /// background.
    clear: [bool; 2],
    root: Retained<DimView>,
    title: Retained<NSTextField>,
    tabbar: Retained<DimView>,
    plus: Retained<DimView>,
    /// Vertical tabs: a scrolling strip on the left.
    sidebar: Retained<NSScrollView>,
    strip: Retained<DimView>,
    side_new: Retained<DimView>,
    side_new_icon: Retained<NSImageView>,
    side_new_text: Retained<NSTextField>,
    /// The floating sidebar's background. It curves outwards into the bars,
    /// so the page beside it keeps its rounded corners.
    peek_shape: Retained<DimView>,
    peek_mask: Retained<objc2_quartz_core::CAShapeLayer>,
    peek_line: Retained<objc2_quartz_core::CAShapeLayer>,
    folders: Vec<FolderDef>,
    folder_views: Vec<FolderView>,
    /// The folder or space being named in place, and the field over its name.
    naming: Option<(Named, Retained<NSTextField>)>,
    folder_add: Retained<DimView>,
    folder_add_icon: Retained<NSImageView>,
    folder_add_text: Retained<NSTextField>,
    folder_rule: Retained<NSView>,
    /// Tab-strip rows from the last layout: (position, extent, what is there).
    rows: Vec<(f64, f64, RowTarget)>,
    drag_origin: Option<(f64, f64)>,
    dragging: bool,
    /// The dragged tab, as it follows the pointer.
    held: Option<Held>,
    /// The picture behind the chrome, when the space has one.
    ink: InkUi,
    /// The cards behind the pages are light, as those are asked to be.
    light: bool,
    spaces: Vec<SpaceDef>,
    /// The space on screen.
    space: usize,
    /// Tab last shown in each space (space index -> tab id).
    space_last: HashMap<usize, u32>,
    spacebar: Retained<DimView>,
    space_chips: Vec<SpaceChip>,
    space_add: Retained<DimView>,
    space_add_icon: Retained<NSImageView>,
    /// The space a dragged tab is being held over, to light it up.
    drop_space: Option<usize>,
    swipe: f64,
    swiped: bool,
    last_wheel: Instant,
    side_edge: Retained<DimView>,
    side_peek: Retained<DimView>,
    side_resize: Retained<DimView>,
    resizing: bool,
    /// The hidden sidebar is floating over the page (mouse at the edge).
    peeking: bool,
    /// Which container the tab pills currently sit in.
    pills_vertical: Option<bool>,
    /// One status-line button per extension, same order as `App::extensions`.
    ext_buttons: Vec<(Retained<DimView>, Retained<NSImageView>)>,
    /// The extensions button: opens the list of extensions and ways to add one.
    ext_all: (Retained<DimView>, Retained<NSImageView>),
    ext_panel: ExtPanel,
    space_panel: SpacePanel,
    /// The one of them that is open, out of its bar.
    drawer: Drawer,
    dl: DownloadsUi,
    /// Holds the active web view. Not flipped: WebKit docks its inspector
    /// at this view's bottom edge.
    content: Retained<NSView>,
    /// The same for the right one of two pages side by side, and the gap
    /// between them, which can be dragged.
    aside: Retained<NSView>,
    split_resize: Retained<DimView>,
    splits: Vec<Split>,
    /// The two tabs the cards were last laid out for.
    paired: Option<(u32, u32)>,
    /// The room of the page, or of two.
    area: NSRect,
    /// The page that was there before this one, still under it while this one
    /// fades in.
    under: Option<Retained<WKWebView>>,
    /// Those before that one, if it had not covered them yet itself.
    deep: Vec<Retained<WKWebView>>,
    /// The page on screen (its web view), as long as nothing is drawn in it
    /// yet: it stays unseen, over the one before.
    awaited: Option<Awaited>,
    /// The page that was awaited goes before anyone saw it: those in `leaving`
    /// are still what is on screen.
    unseen: bool,
    /// Pages that stay awake out of the window while a tab is held, as they may
    /// be back in a moment.
    awake: Vec<Retained<WKWebView>>,
    /// The half of the page a dragged tab is held over (right?), made free.
    drop_side: Option<bool>,
    /// The tab that was active before the one that is now.
    before: Option<u32>,
    /// The tab that was active when one was last pressed. (A press goes to
    /// that tab at once, also when it turns out to be the start of a drag.)
    pressed_from: Option<u32>,
    /// A dragged tab whose own page made way for the one it may join.
    lifted: Option<u32>,
    drop_place: DropPlace,
    /// Where one was just let go over the page.
    drop_at: Option<NSPoint>,
    progress: Retained<NSView>,
    status: Retained<DimView>,
    back: (Retained<DimView>, Retained<NSImageView>),
    forward: (Retained<DimView>, Retained<NSImageView>),
    reload: (Retained<DimView>, Retained<NSImageView>),
    address: Retained<DimView>,
    address_text: Retained<NSTextField>,
    info: Retained<NSTextField>,
    hint: Retained<DimView>,
    hint_text: Retained<NSTextField>,
    palette: PaletteUi,
    tabs: Vec<Tab>,
    active: usize,
    hover_tab: Option<u32>,
    /// Closed tabs: when (a count) and their address.
    closed: Vec<(u64, String)>,
    /// Changed since it was last saved.
    unsaved: bool,
    /// It was closed, and only waits for Dim to quit or a new window.
    gone: bool,
    /// A private window's own downloads, as in `App`; they go with it.
    stopped: Vec<StoppedDownload>,
    downloads: Vec<(String, String)>,
    notice: String,
    notice_seq: u64,
    title_h: f64,
    /// The sidebar was on screen at the last layout (to slide it in or out).
    side_shown: bool,
    /// When it will have slid out of sight.
    side_leaves: Option<Instant>,
    /// The tabs are changing sides.
    changed: Option<sides::Changed>,
    /// Pages that were just left, for another space or other cards: under the
    /// ones that take their place, until those have faded in. So long, ink
    /// that was bare stays bare too.
    leaving: Vec<Retained<NSView>>,
    /// The pages on screen come back out of `leaving`: how much of them is still
    /// seen, and which of those there came after them.
    way_back: Option<(f64, usize)>,
    fades: Option<Instant>,
}

/// Everything Dim knows. `w` is the window being worked on; the others
/// wait in `others` and are swapped in when an event is for them.
pub struct App {
    mtm: MainThreadMarker,
    handler: Retained<Handler>,
    w: Win,
    others: Vec<Win>,
    /// The window the user is in (commands and links go there).
    key: isize,
    notice_counter: u64,
    next_folder: u32,
    /// Version of a newer release, once Sparkle has found one.
    update: Option<String>,
    /// Sparkle, in release builds.
    updater: Option<updater::Updater>,
    /// The Settings window, built the first time it is opened.
    settings: Option<SettingsUi>,
    /// Compiled hosts to block: the built-in ones, and the user's own.
    rules: Option<Retained<WKContentRuleList>>,
    own_rules: Option<Retained<WKContentRuleList>>,
    /// Runs web extensions (same format Safari uses) in every tab.
    ext_controller: Retained<WKWebExtensionController>,
    extensions: Vec<(String, Retained<WKWebExtensionContext>)>,
    /// The extension popup shown last.
    ext_popup: Option<Retained<WKWebExtensionAction>>,
    /// 1Password's Chrome extension, as another browser has it.
    bridge: bool,
    bridge_busy: bool,
    /// Path of each running extension, same order.
    ext_paths: Vec<String>,
    /// Every extension the user added (running or switched off).
    ext_items: Vec<ExtItem>,
    /// Safari extensions installed on this Mac (paths to .appex).
    safari_found: Vec<String>,
    ext_menu: Retained<NSMenu>,
    /// The full filter lists; used instead of `rules` once present.
    full: Vec<Retained<WKContentRuleList>>,
    /// Chunks still on their way: (id, list), and how many we wait for.
    full_pending: Vec<(String, Option<Retained<WKContentRuleList>>, usize)>,
    full_expected: usize,
    full_building: bool,
    /// The last refresh got every list; how many in a row did not; and the
    /// next look at them.
    lists_complete: bool,
    lists_failed: u32,
    lists_timer: Option<Retained<NSTimer>>,
    downloading: HashMap<usize, ActiveDownload>,
    stopped: Vec<StoppedDownload>,
    download_ticking: bool,
    /// Finished downloads (name, path), newest first.
    downloads: Vec<(String, String)>,
    /// `Event::Save` is on its way.
    save_due: bool,
    /// Windows that can be reopened, and a count that orders them among
    /// closed tabs.
    closed_windows: Vec<ClosedWindow>,
    closed_count: u64,
    /// Waiting for downloads to pause, to quit then.
    quitting: bool,
    /// There was a private window.
    private_used: bool,
    /// Tests: quit while downloads run? And the last right-click menu.
    quit_answer: bool,
    /// Everything is saved and Dim is about to be gone.
    over: bool,
    /// The user was asked about unsaved pages, or there are none.
    may_quit: bool,
    context_menu: Option<Retained<NSMenu>>,
    next_id: u32,
    icons: HashMap<String, Retained<NSImage>>,
    globe: Option<Retained<NSImage>>,
    data_dir: std::path::PathBuf,
    history: History,
    config: Config,
    user_agent_suffix: String,
    ephemeral: bool,
    /// Driven by the test harness: never take focus, always paint.
    test: bool,
    /// Inside `animated`: layout changes are being animated.
    in_motion: bool,
    /// The ink being painted, and how its knobs were left last time.
    ink: Option<InkSession>,
    ink_last: crate::ink::Settings,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<(Option<isize>, Event)>> = const { RefCell::new(VecDeque::new()) };
    static DRAINING: Cell<bool> = const { Cell::new(false) };
}

/// Queue an event; handle it now unless we are already inside a handler.
pub fn dispatch(ev: Event) {
    dispatch_to(None, ev);
}

/// Queue an event that happened in the window with this number (`None`:
/// wherever the user is, or the window the event's tab belongs to).
pub fn dispatch_to(window: Option<isize>, ev: Event) {
    QUEUE.with(|q| q.borrow_mut().push_back((window, ev)));
    if DRAINING.get() {
        return;
    }
    drain();
}

/// Clears the "handling events" mark even if a handler panics, so one bad
/// event cannot leave every later one waiting in the queue for good.
struct Draining;

impl Drop for Draining {
    fn drop(&mut self) {
        DRAINING.set(false);
    }
}

fn drain() {
    let _mark = Draining;
    DRAINING.set(true);
    while let Some((window, ev)) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
        APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                app.route(window, ev);
            }
        });
    }
    DRAINING.set(false);
}

/// Run `f` on the app state from a callback that must answer right away
/// (WebKit asking for a new tab). Events raised meanwhile are queued and
/// handled afterwards, exactly as inside `dispatch`. `None` if a handler
/// is already running.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    if DRAINING.get() {
        return None;
    }
    DRAINING.set(true);
    let out = {
        let _mark = Draining;
        APP.with(|a| a.borrow_mut().as_mut().map(f))
    };
    drain();
    out
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

impl App {
    pub fn handle(&mut self, ev: Event) {
        match ev {
            // (In tests macOS may hand a copy the focus when another one quits:
            // that must not change the window they are working on.)
            Event::Focused if self.test => {}
            Event::Focused => {
                self.key = self.w.id;
                ext::set_focused(&self.w.ext_win);
                unsafe { self.ext_controller.didFocusWindow(Some(&ExtWindow::proto(&self.w.ext_win))) };
            }
            Event::WindowClosing => self.window_closing(),
            Event::NewWindow(private) => self.new_window(private),
            Event::Internal { web, page, link, clicked } => self.own_link(web, &page, &link, clicked),
            Event::Source(url, html) => {
                let i = self.insert_tab(None);
                self.activate(i);
                self.w.tabs[i].internal = Some("source");
                self.show_own(i, &pages::source(&url, &html));
                self.layout();
            }
            Event::DataCleared(what, reload) => {
                self.set_notice(&what);
                if let Some(id) = reload
                    && self.locate(|t| t.id == id)
                    && let Some(i) = self.index_of(id) {
                        self.reload_tab(i, false);
                    }
            }
            Event::Click(role, arg) => self.click(role, arg),
            Event::Drag(x, done) => self.drag_sidebar(x, done),
            Event::SplitDrag(x, done) => self.drag_split(x, done),
            Event::Context(Role::Space, i) => self.toggle_space_panel(i as usize),
            Event::Context(role, id) => self.item_context_menu(role, id),
            Event::TabDrag { id, x, y, done } => self.tab_drag(id, x, y, done),
            Event::Scroll { dx, began, gesture, momentum } => self.space_scroll(dx, began, gesture, momentum),
            Event::SpaceMenu { code, id, arg } => self.picked(code, id, arg),
            Event::Rules(rules) => {
                self.rules = rules;
                self.apply_rules();
            }
            Event::OwnRules(rules) => {
                self.own_rules = rules;
                self.apply_rules();
            }
            Event::LookAtLists => self.look_at_lists(),
            Event::Woke => self.woke(),
            Event::FullBuilt(chunks) => self.full_built(chunks),
            Event::FullRule { id, list, rules, fresh } => self.full_rule(id, list, rules, fresh),
            Event::ExtensionRead { path, safari, ask, result } => self.extension_read(path, safari, ask, result),
            Event::SafariExtensions(found) => {
                self.safari_found = found;
                self.rebuild_ext_menu();
            }
            Event::Notice(text) => self.set_notice(&text),
            Event::BridgeFound(found) => {
                self.bridge = found;
                self.rebuild_ext_menu();
            }
            Event::BridgeFetched(result) => {
                self.bridge_busy = false;
                match result {
                    Ok(()) => {
                        let path = crate::bridge::settle(&self.data_dir.join("extensions"));
                        self.parse_extension(&path.to_string_lossy(), false, true);
                    }
                    Err(e) => {
                        eprintln!("dim: 1Password was not added: {e}");
                        self.set_notice("1Password could not be downloaded; try again later");
                    }
                }
            }
            Event::BridgeRan(ready) => self.bridge_ran(ready),
            Event::ExtMenu(tag) => self.ext_menu_action(tag),
            Event::ExtAnswer { path, more, yes } => self.ext_answer(&path, more, yes),
            Event::ExtLoad(id, url) => {
                if let Some(i) = self.index_of(id) {
                    self.load(i, &url);
                }
            }
            Event::ExtActivate(id) => {
                if let Some(i) = self.index_of(id) {
                    self.activate(i);
                }
            }
            Event::ExtPopup(action, ctx) => self.show_ext_popup(action, &ctx),
            Event::ExtClose(id) => {
                if let Some(i) = self.index_of(id) {
                    self.close_tab_now(i);
                }
            }
            Event::Blocked(ptr) => {
                if let Some(i) = self.index_of_web(ptr) {
                    self.w.tabs[i].blocked += 1;
                    if i == self.w.active {
                        self.refresh_status();
                    }
                }
            }
            Event::Active => {
                self.sync_default();
                self.each_win(|a| a.paint_tabs());
            }
            Event::Inactive => {
                self.save_all();
                self.each_win(|a| a.paint_tabs());
            }
            Event::Reopen => {
                if self.w.gone {
                    self.new_window(false);
                }
            }
            Event::Save => self.save_changed(),
            Event::Paused => self.paused(),
            Event::MakeDefault => {
                let app = NSBundle::mainBundle().bundleURL();
                let ws = NSWorkspace::sharedWorkspace();
                for scheme in ["http", "https"] {
                    ws.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(&app, &ns(scheme), None);
                }
            }
            Event::Update(version) => {
                if version.is_some() {
                    self.update = version;
                    self.each_win(|a| a.refresh_status());
                }
            }
            Event::TitleDoubleClick => self.title_double_click(),
            Event::Setting(tag) if tag >= ink_ui::FIRST_TAG => self.ink_button(tag),
            Event::Setting(tag) => self.setting_changed(tag),
            Event::Ink(ev) => self.ink_event(ev),
            Event::Sight => self.sight_changed(),
            Event::PermissionsChanged => {
                if let Some(ui) = &self.settings {
                    ui.sync_permissions();
                }
            }
            Event::ToggleBlocker => {
                self.set_blocking(!self.config.block_trackers);
                self.config.save(&self.data_dir);
                self.set_notice(if self.config.block_trackers { "blocking on — reload to apply" } else { "blocking off — reload to apply" });
            }
            Event::Download(key, state) => self.download_event(key, state),
            Event::FindCount(text, n) => {
                if self.w.palette.open && self.w.palette.mode == PaletteMode::Find && self.palette_text() == text {
                    self.w.palette.find_total = n;
                    self.w.palette.find_index = if n > 0 { 1 } else { 0 };
                    self.show_find_count();
                }
            }
            Event::DownloadTick => self.download_tick(),
            Event::Middle(Role::Tab, id) => {
                if let Some(i) = self.index_of(id) {
                    self.close_tab(i);
                }
            }
            Event::Middle(..) => {}
            // (A dialog or another app's panel is not one of `each_win`.)
            Event::Pressed(id, at) => {
                if std::iter::once(&self.w).chain(&self.others).any(|w| w.id == id) {
                    self.each_win(|a| {
                        a.press_past_drawer((a.w.id == id).then_some(at));
                        if a.w.id == id {
                            a.press_page(at);
                        }
                    });
                }
            }
            Event::CloseDrawer => self.close_drawer(),
            Event::Opacity(v, done) => self.fade_space(v, done),
            Event::Hover(role, arg, inside) => self.hover(role, arg, inside),
            Event::Web(id) => self.web_changed(id),
            Event::Finished(ptr) => self.finished(ptr),
            Event::NavStarted(ptr, nav) => self.nav_started(ptr, nav),
            Event::NavCommitted(ptr, nav) => self.nav_committed(ptr, nav),
            Event::Failed { web, nav, url, message, code, leaf } => self.failed(web, nav, url, message, code, leaf),
            Event::PopupBlocked(ptr, url) => self.popup_blocked(ptr, url),
            Event::Crashed(ptr) => self.crashed(ptr),
            Event::Stayed(ptr) => self.stayed(ptr),
            Event::Closed(ptr) => {
                if let Some(i) = self.index_of_web(ptr) {
                    self.close_tab_now(i);
                }
            }
            Event::Touched(ptr) => {
                if let Some(i) = self.index_of_web(ptr) {
                    self.w.tabs[i].nav.touched = true;
                }
            }
            Event::Unsaved(what, tabs) => self.unsaved(what, tabs),
            Event::Leave(what) => self.leave(what),
            Event::LeftEmpty(ptr) => self.left_empty(ptr),
            Event::Emptied(ptr) => self.emptied(ptr),
            Event::Layout => self.layout(),
            Event::PaletteGone => self.palette_gone(),
            Event::PageGone(web) => self.page_gone(web),
            Event::Faded(t) => self.faded(t),
            Event::Drawn(web) => self.drawn(web, true),
            Event::NotDrawn(web) => self.drawn(web, false),
            Event::PageReady(web) => self.page_ready(web),
            Event::Poured => self.poured(),
            Event::PaletteText => self.palette_changed(),
            Event::NameText => self.name_typed(),
            Event::NameDone(tag, keep) => {
                if self.w.naming.as_ref().is_some_and(|n| n.0.tag() == tag) {
                    self.finish_naming(keep);
                }
            }
            Event::PaletteKey(key) => self.palette_key(key),
            Event::Cmd(cmd) => self.run(cmd),
            Event::Open { url, background } => {
                if self.w.gone {
                    self.new_window(false);
                }
                // A link that launched Dim replaces the lone start page.
                let fresh = self.w.tabs.len() == 1 && self.w.tabs[0].url.is_empty() && self.w.tabs[0].pending.is_none() && !self.w.tabs[0].nav.popup;
                if fresh && !background {
                    self.load(0, &url);
                    self.refresh();
                } else {
                    self.add_tab(Some(&url), None, background);
                    self.layout();
                }
            }
            Event::OpenFrom { web, url, background } => self.open_from(web, &url, background),
            Event::IconUrl(id, url) => self.want_icon(id, url),
            Event::Icon(url, bytes) => self.got_icon(url, bytes),
            Event::ClearNotice(seq) => {
                if seq == self.w.notice_seq {
                    self.w.notice.clear();
                    self.refresh_status();
                }
            }
            Event::Control(req, reply) => self.control(&req, reply),
        }
    }

    /// The sidebar's edge is dragged to `x`, or was (`done`).
    fn drag_sidebar(&mut self, x: f64, done: bool) {
        let w = self.w.root.bounds().size.width;
        self.w.resizing = !done;
        self.config.sidebar_width = x.clamp(160.0, 520.0f64.min(w * 0.6)) as i32;
        if done {
            self.config.save(&self.data_dir);
            // A floating sidebar closes if the drag ended outside it.
            if self.w.peeking && x > self.config.sidebar_width as f64 + 4.0 {
                self.w.peeking = false;
            }
            // The width is shared: other windows follow on release.
            self.each_win(|a| a.layout());
        }
        self.layout();
    }

    /// An extension has a popup to show: under its button.
    fn show_ext_popup(&mut self, action: Retained<WKWebExtensionAction>, ctx: &WKWebExtensionContext) {
        let index = self.extensions.iter().position(|e| std::ptr::eq(Retained::as_ptr(&e.1), ctx));
        if let (Some(i), Some(popover)) = (index, unsafe { action.popupPopover() }) {
            let Some((button, _)) = self.w.ext_buttons.get(i) else { return };
            if let (true, Some(web)) = (self.test, unsafe { action.popupWebView() }) {
                unsafe {
                    if web.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
                        let _: () = msg_send![&*web, _setWindowOcclusionDetectionEnabled: false];
                    }
                }
            }
            popover.showRelativeToRect_ofView_preferredEdge(button.bounds(), button, NSRectEdge::MinY);
            self.ext_popup = Some(action);
        }
    }

    fn title_double_click(&self) {
        // What a Mac title bar does, following the setting in
        // System Settings → Desktop & Dock ("Double-click a
        // window's title bar to"). The default fills the screen.
        let action = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleActionOnDoubleClick")).map(|s| s.to_string()).unwrap_or_default();
        match action.as_str() {
            "Minimize" => self.w.window.miniaturize(None),
            "None" => {}
            _ => self.w.window.zoom(None),
        }
    }
}
