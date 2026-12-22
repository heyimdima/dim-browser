//! Dim's state and behaviour. Everything runs on the main thread;
//! callbacks become `Event`s that are handled one at a time.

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
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[path = "ink_ui.rs"]
mod ink_ui;
use ink_ui::{Ink, InkDef, InkSession, InkUi};

// Look.
const BG: u32 = 0x0D0F12;
const TEXT: u32 = 0xE3E7ED;
const MUTED: u32 = 0x8F98A8;
const FAINT: u32 = 0x5B6474;
const ACCENT: u32 = 0x74A7FF;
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
/// How long every animation in Dim takes, in seconds. Short on purpose:
/// enough to show what moved, not enough to wait for.
const MOTION: f64 = 0.16;
/// How dark the frosted chrome is (0 = clear glass, 1 = solid).
const CHROME_TINT: f64 = 0.62;
const SPACE_COLORS: &[(&str, u32)] = &[
    ("Blue", 0x74A7FF),
    ("Red", 0xF2777A),
    ("Orange", 0xF99157),
    ("Yellow", 0xFFCC66),
    ("Green", 0x99CC99),
    ("Teal", 0x66CCCC),
    ("Purple", 0xCC99CC),
    ("Gray", 0xA0A8B8),
];

/// A named, colored group of tabs (Work, Personal, …).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SpaceDef {
    name: String,
    color: u32,
    /// Its theme, if one was painted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ink: Option<InkDef>,
}

/// `spaces.json`: the spaces, plus which space each saved tab is in
/// (same order as the session's tabs).
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct SpacesFile {
    spaces: Vec<SpaceDef>,
    active: usize,
    tab_spaces: Vec<usize>,
    /// Icon address of each saved tab, so a sleeping tab keeps its icon.
    tab_icons: Vec<String>,
    folders: Vec<FolderDef>,
    /// Folder id and kept address of each saved tab, same order.
    tab_folders: Vec<Option<u32>>,
    tab_homes: Vec<Option<String>>,
}

/// A folder in a space's sidebar. Tabs kept in it behave like bookmarks:
/// closing one puts it back to sleep at its kept address.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct FolderDef {
    id: u32,
    name: String,
    space: usize,
    open: bool,
}

/// The field naming folder `id` has this tag plus `id`.
pub const NAMING: isize = 1 << 40;

struct FolderView {
    row: Retained<DimView>,
    icon: Retained<NSImageView>,
    /// Open or closed, at the right end.
    chevron: Retained<NSImageView>,
    name: Retained<NSTextField>,
}

#[derive(Clone, Copy, PartialEq)]
enum RowTarget {
    Folder(u32),
    Tab(u32),
}

/// One extension the user added, in `extensions/extensions.json`.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ExtItem {
    /// An installed Safari extension (.appex) rather than a folder.
    safari: bool,
    path: String,
    enabled: bool,
    /// Where its pages live: webkit-extension://<host>. Its database is kept
    /// under this address, so it must not change; it is random, so websites
    /// cannot recognise anyone by it.
    #[serde(default = "new_host")]
    host: String,
    /// What it calls itself, for when it is switched off.
    #[serde(default)]
    name: String,
}

fn new_host() -> String {
    NSUUID::new().UUIDString().to_string().to_lowercase()
}

struct ActiveDownload {
    name: String,
    path: String,
    /// Where it came from, so it can be started again.
    url: String,
    download: Retained<WKDownload>,
    started: Instant,
    /// Bytes and time at the last tick, and the smoothed rate (bytes/s).
    last_bytes: i64,
    last_at: Instant,
    speed: f64,
}

/// A download that was cancelled or failed; it can be restarted.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct StoppedDownload {
    name: String,
    url: String,
    failed: bool,
    /// The partial file, and WebKit's resume data (base64) when the server
    /// allows continuing where it stopped.
    #[serde(default)]
    path: String,
    #[serde(default)]
    resume: Option<String>,
}

impl StoppedDownload {
    /// Can continue from the partial file instead of starting over.
    fn resumable(&self) -> bool {
        self.resume.is_some() && std::path::Path::new(&self.path).exists()
    }
}

/// `downloads.json`.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct DownloadsFile {
    done: Vec<(String, String)>,
    stopped: Vec<StoppedDownload>,
}

/// What a row of the downloads panel refers to.
#[derive(Clone, Copy)]
enum DownloadRow {
    Active(usize),
    Stopped(usize),
    Done(usize),
}

struct DownloadRowView {
    row: Retained<NSView>,
    name: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    track: Retained<NSView>,
    bar: Retained<NSView>,
    button: Retained<DimView>,
    icon: Retained<NSImageView>,
}

/// The downloads button and the panel it opens.
struct DownloadsUi {
    button: Retained<DimView>,
    button_icon: Retained<NSImageView>,
    popover: Retained<NSPopover>,
    panel: Retained<DimView>,
    title: Retained<NSTextField>,
    clear: Retained<DimView>,
    clear_text: Retained<NSTextField>,
    empty: Retained<NSTextField>,
    scroll: Retained<NSScrollView>,
    list: Retained<DimView>,
    rows: Vec<DownloadRowView>,
    /// What each visible row is, top to bottom.
    shown: Vec<DownloadRow>,
}

const DL_W: f64 = 340.0;
const DL_ROW_H: f64 = 48.0;
/// Rows visible before the list scrolls.
const DL_ROWS: usize = 8;

fn bytes_text(n: f64) -> String {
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
    fn bytes(&self) -> (i64, i64) {
        let progress: Option<Retained<NSProgress>> = unsafe { msg_send![&*self.download, progress] };
        progress.map(|p| (p.completedUnitCount(), p.totalUnitCount())).unwrap_or((0, 0))
    }

    /// "12.4 of 80.0 MB · 2.1 MB/s"
    fn detail(&self) -> String {
        let (done, total) = self.bytes();
        let size = if total > 0 { format!("{} of {}", bytes_text(done as f64), bytes_text(total as f64)) } else { bytes_text(done as f64) };
        format!("{size} · {}/s", bytes_text(self.speed))
    }

    fn fraction(&self) -> f64 {
        let (done, total) = self.bytes();
        if total > 0 { (done as f64 / total as f64).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// "42%" when the size is known, otherwise how much has arrived.
    fn progress(&self) -> String {
        let progress: Option<Retained<NSProgress>> = unsafe { msg_send![&*self.download, progress] };
        let Some(p) = progress else { return String::new() };
        let (done, total) = (p.completedUnitCount(), p.totalUnitCount());
        if total > 0 {
            format!("{:.0}%", (done as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
        } else {
            format!("{:.1} MB", done as f64 / 1_048_576.0)
        }
    }
}

struct SpaceChip {
    chip: Retained<DimView>,
    dot: Retained<NSView>,
    name: Retained<NSTextField>,
}
const TAB_MAX_W: f64 = 220.0;
const PALETTE_W: f64 = 640.0;
const INPUT_H: f64 = 46.0;
const ROW_H: f64 = 32.0;
const ROWS: usize = 9;

pub enum Key {
    Enter(bool),
    Escape,
    Up,
    Down,
}

pub enum Download {
    /// (file name, full path, the download itself)
    Started(String, String, Retained<WKDownload>),
    Finished,
    /// With what WebKit needs to continue it later, when it offers that.
    Failed(Option<Vec<u8>>),
    /// A cancel finished: (name, address, partial file, resume data).
    Stopped(String, String, String, Option<Vec<u8>>),
}

/// WebKit files cookies and extension data under the app, not under Dim's
/// data folder. A profile with its own folder (DIM_DATA_DIR) gets its own of
/// those too, so it can never touch the user's.
fn own_profile() -> Option<Retained<NSUUID>> {
    let dir = std::path::PathBuf::from(std::env::var_os("DIM_DATA_DIR")?);
    // Tests get a new folder every time; its name alone keeps them from
    // leaving a new store behind on each run.
    let test = std::env::var_os("DIM_TEST").is_some();
    let key = if test { dir.file_name()?.to_string_lossy().to_string() } else { dir.to_string_lossy().to_string() };
    let hex: String = crate::host::id_of(key.as_bytes()).bytes().map(|b| char::from_digit((b - b'a') as u32, 16).unwrap_or('0')).collect();
    // The marks of a random UUID, which WebKit asks for.
    let text = format!("{}-{}-4{}-8{}-{}", &hex[..8], &hex[8..12], &hex[13..16], &hex[17..20], &hex[20..32]);
    NSUUID::initWithUUIDString(NSUUID::alloc(), &ns(&text))
}

fn data_store(mtm: MainThreadMarker) -> Retained<WKWebsiteDataStore> {
    match own_profile() {
        Some(id) => unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&id, mtm) },
        None => unsafe { WKWebsiteDataStore::defaultDataStore(mtm) },
    }
}

/// Let pages draw as often as the display does. WebKit otherwise keeps them
/// near 60 frames a second, also on a 120 Hz display. The setting is not
/// public: without it, pages stay at 60.
fn full_frame_rate(prefs: &objc2_web_kit::WKPreferences) {
    use objc2::runtime::{AnyObject, NSObjectProtocol};
    thread_local! {
        static CAP: Option<Retained<AnyObject>> = {
            let class = objc2::class!(WKPreferences);
            let known: bool = unsafe { msg_send![class, respondsToSelector: objc2::sel!(_features)] };
            let all: Option<Retained<objc2_foundation::NSArray<AnyObject>>> = if known { unsafe { msg_send![class, _features] } } else { None };
            all.and_then(|all| all.iter().find(|f| {
                let key: Option<Retained<NSString>> = unsafe { msg_send![&**f, valueForKey: ns_string!("key")] };
                key.is_some_and(|k| k.to_string() == "PreferPageRenderingUpdatesNear60FPSEnabled")
            }))
        };
    }
    CAP.with(|cap| {
        if let Some(cap) = cap && prefs.respondsToSelector(objc2::sel!(_setEnabled:forFeature:)) {
            let _: () = unsafe { msg_send![prefs, _setEnabled: false, forFeature: &**cap] };
        }
    });
}

/// Where compiled block lists are kept; also one per profile.
fn rule_store(mtm: MainThreadMarker) -> Option<Retained<WKContentRuleListStore>> {
    match std::env::var_os("DIM_DATA_DIR") {
        Some(dir) => {
            let dir = std::path::PathBuf::from(dir).join("rules");
            let url = NSURL::fileURLWithPath_isDirectory(&ns(&dir.to_string_lossy()), true);
            unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm) }
        }
        None => unsafe { WKContentRuleListStore::defaultStore(mtm) },
    }
}

fn extension_controller(mtm: MainThreadMarker) -> Retained<WKWebExtensionController> {
    unsafe {
        let config = if std::env::var_os("DIM_EPHEMERAL").is_some() {
            WKWebExtensionControllerConfiguration::nonPersistentConfiguration(mtm)
        } else if let Some(id) = own_profile() {
            let config = WKWebExtensionControllerConfiguration::configurationWithIdentifier(&id, mtm);
            config.setDefaultWebsiteDataStore(Some(&data_store(mtm)));
            config
        } else {
            WKWebExtensionControllerConfiguration::defaultConfiguration(mtm)
        };
        WKWebExtensionController::initWithConfiguration(WKWebExtensionController::alloc(mtm), &config)
    }
}

fn is_bridge(path: &str) -> bool {
    path.ends_with(&format!("/extensions/{}", crate::bridge::FOLDER))
}

fn is_1password(path: &str) -> bool {
    is_bridge(path) || path.ends_with("/1Password.appex")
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

pub enum Event {
    Download(usize, Download),
    Context(Role, u32),
    /// How many times the find text occurs on the page (text, count).
    FindCount(String, usize),
    /// Refresh the progress readout while downloads run.
    DownloadTick,
    /// Painting a space's ink.
    Ink(Ink),
    /// A tab is being dragged: pointer in window coordinates.
    TabDrag { id: u32, x: f64, y: f64, done: bool },
    /// Sidebar resize: pointer x in the window, and whether the drag ended.
    Drag(f64, bool),
    Scroll { dx: f64, began: bool, gesture: bool, momentum: bool },
    SpaceMenu(isize),
    /// The compiled block list is ready (None: compile failed).
    Rules(Option<Retained<WKContentRuleList>>),
    Blocked(usize),
    /// An extension asked to show or close a tab (tab id).
    ExtActivate(u32),
    ExtClose(u32),
    ExtPopup(Retained<WKWebExtensionAction>, Retained<WKWebExtensionContext>),
    /// A web extension was read from disk (or failed to).
    ExtensionRead { path: String, safari: bool, ask: bool, result: Result<Retained<WKWebExtension>, String> },
    SafariExtensions(Vec<String>),
    ExtMenu(isize),
    /// The background conversion of the full filter lists finished.
    FullBuilt(Option<Vec<blocker::Chunk>>),
    /// One full-list chunk came back from WebKit (found or compiled).
    FullRule { id: String, list: Option<Retained<WKContentRuleList>>, rules: usize, fresh: bool },
    ToggleBlocker,
    /// A `dim://` link was clicked on one of Dim's own pages (web view, link).
    Internal(usize, String),
    /// A page's source arrived (address, markup): show it in a tab.
    Source(String, String),
    /// Website data was cleared (what to say; reload the page if true).
    DataCleared(String, bool),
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
    /// "Proceed anyway" was clicked on a certificate error page.
    CertProceed(usize),
    MakeDefault,
    /// Dim came to the front.
    Active,
    Click(Role, u32),
    Middle(Role, u32),
    Hover(Role, u32, bool),
    /// A web view's title, URL, progress or loading state changed (tab id).
    Web(u32),
    Finished(usize),
    Failed(usize, String, String, i64),
    Crashed(usize),
    Closed(usize),
    Layout,
    PaletteText,
    /// A folder's name is being typed in its row, or that is over (its id,
    /// and whether to keep what was typed).
    NameText,
    NameDone(u32, bool),
    PaletteKey(Key),
    Cmd(Command),
    Open { url: String, background: bool },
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
}

struct Tab {
    id: u32,
    web: Retained<WKWebView>,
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
    /// Host with a bad certificate, while its error page offers to proceed.
    cert_host: Option<String>,
    /// Showing one of Dim's own pages ("history"), whose `dim://` links
    /// are honoured.
    internal: Option<&'static str>,
    /// Its page is see-through.
    clear: bool,
    zoom: f64,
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

struct RowView {
    row: Retained<DimView>,
    icon: Retained<NSTextField>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
}

struct PaletteUi {
    scrim: Retained<DimView>,
    panel: Retained<NSView>,
    fx: Retained<NSVisualEffectView>,
    glass: Retained<NSImageView>,
    input: Retained<NSTextField>,
    rule: Retained<NSView>,
    rows: Vec<RowView>,
    open: bool,
    mode: PaletteMode,
    items: Vec<Item>,
    selected: usize,
    found: Option<bool>,
    /// Find in page: "2 of 5" beside the input.
    count: Retained<NSTextField>,
    find_total: usize,
    find_index: usize,
    /// Where the pointer was when the rows were last laid out. A row only
    /// takes the selection once the pointer has moved from there, so a
    /// mouse left resting under the palette cannot change what Enter runs.
    pointer: NSPoint,
}

/// One browser window: its chrome and everything that belongs to it.
pub struct Win {
    /// The window's number, which events carry to say where they came from.
    id: isize,
    /// Where this window's tabs and spaces are saved (none for private).
    dir: Option<std::path::PathBuf>,
    /// A private window: nothing is saved and its site data is forgotten.
    private: bool,
    /// This window as extensions see it.
    ext_win: Retained<ExtWindow>,
    window: Retained<NSWindow>,
    /// The page area shows the window behind it (the tour's page is up).
    clear: bool,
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
    /// The folder being named in place, and the field over its name.
    naming: Option<(u32, Retained<NSTextField>)>,
    folder_add: Retained<DimView>,
    folder_add_icon: Retained<NSImageView>,
    folder_add_text: Retained<NSTextField>,
    folder_rule: Retained<NSView>,
    /// Tab-strip rows from the last layout: (position, extent, what is there).
    rows: Vec<(f64, f64, RowTarget)>,
    drag_origin: Option<(f64, f64)>,
    dragging: bool,
    /// A picture of the dragged tab that follows the pointer, and where
    /// in the tab it was grabbed.
    drag_ghost: Option<Retained<NSWindow>>,
    drag_grab: (f64, f64),
    /// The picture behind the chrome, when the space has one.
    ink: InkUi,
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
    dl: DownloadsUi,
    /// Holds the active web view. Not flipped: WebKit docks its inspector
    /// at this view's bottom edge.
    content: Retained<NSView>,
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
    closed: Vec<String>,
    notice: String,
    notice_seq: u64,
    title_h: f64,
    /// The sidebar was on screen at the last layout (to slide it in or out).
    side_shown: bool,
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
    rules: Option<Retained<WKContentRuleList>>,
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
    downloading: HashMap<usize, ActiveDownload>,
    stopped: Vec<StoppedDownload>,
    download_ticking: bool,
    /// Finished downloads (name, path), newest first.
    downloads: Vec<(String, String)>,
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
    /// Hosts whose certificate the user chose to accept, for this run only.
    static CERT_OK: RefCell<std::collections::HashSet<String>> = RefCell::new(std::collections::HashSet::new());
}

pub fn cert_allowed(host: &str) -> bool {
    CERT_OK.with(|c| c.borrow().contains(host))
}

/// "host" of a URL, without port.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|p| p.1).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map(|p| p.1).unwrap_or(authority);
    host.split(':').next().unwrap_or("").to_ascii_lowercase()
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

/// Smooth out a plain mouse wheel over a page. False if the event is anything
/// else (a trackpad, a smooth wheel, our own lists, ⌃ + wheel) or animations
/// are off, and should go on as it is.
fn glide_wheel(ev: &NSEvent) -> bool {
    let plain = ev.phase().is_empty() && ev.momentumPhase().is_empty() && !ev.hasPreciseScrollingDeltas();
    let (dx, dy) = (ev.scrollingDeltaX(), ev.scrollingDeltaY());
    if !plain || (dx == 0.0 && dy == 0.0) || ev.modifierFlags().contains(NSEventModifierFlags::Control) {
        return false;
    }
    let at = ev.locationInWindow();
    let top = ev.window(MainThreadMarker::new().unwrap()).and_then(|w| w.contentView()).and_then(|c| unsafe { c.superview() });
    let mut view = top.and_then(|t| t.hitTest(at));
    while let Some(v) = view {
        match v.downcast::<WKWebView>() {
            Ok(web) => {
                if !with_app(|app| app.motion()).unwrap_or(false) {
                    return false;
                }
                glide::wheel(&web, dx, dy, at, ev.modifierFlags());
                return true;
            }
            Err(v) => view = unsafe { v.superview() },
        }
    }
    false
}

/// How far a mouse wheel moved, along whichever axis it moved most. A slow
/// notch on a plain wheel reports as little as 0.1 lines but is still a whole
/// step; smooth wheels report points, where that little is just jitter.
fn wheel_step(dx: f64, dy: f64, precise: bool) -> f64 {
    let d = if dx.abs() > dy.abs() { dx } else { dy };
    if precise || d == 0.0 { d } else { d.signum() * d.abs().max(1.0) }
}

/// Lay out one tab pill and its parts.
fn place_pill(v: &TabView, x: f64, y: f64, w: f64, h: f64, hint: &str) {
    v.pill.setHidden(false);
    v.pill.setFrame(rect(x, y, w, h));
    let compact = w < 72.0;
    v.icon.setFrame(rect(if compact { (w - 16.0) / 2.0 } else { 8.0 }, (h - 16.0) / 2.0, 16.0, 16.0));
    v.title.setHidden(compact);
    place(&v.title, 30.0, h / 2.0, w - 30.0 - 34.0);
    place(&v.hint, w - 32.0, h / 2.0, 28.0);
    v.close.setFrame(rect(w - 23.0, (h - 18.0) / 2.0, 18.0, 18.0));
    set_text(&v.hint, hint);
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

/// Safari's version, so sites that sniff the user agent see a current Safari.
fn safari_version() -> String {
    NSBundle::bundleWithPath(ns_string!("/Applications/Safari.app"))
        .and_then(|b| b.objectForInfoDictionaryKey(ns_string!("CFBundleShortVersionString")))
        .and_then(|v| v.downcast::<NSString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "18.0".into())
}

/// Build one browser window and its chrome (no tabs yet).
fn build_win(mtm: MainThreadMarker, handler_ref: &Retained<Handler>, bounds: Option<[i32; 4]>, dir: Option<std::path::PathBuf>, private: bool) -> Win {
    let handler = handler_ref.clone();
    let frame = match bounds {
        Some([x, y, w, h]) if w >= 480 && h >= 320 => rect(x as f64, y as f64, w as f64, h as f64),
        _ => rect(160.0, 140.0, 1280.0, 820.0),
    };
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable
                | NSWindowStyleMask::FullSizeContentView,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitle(ns_string!("Dim"));
    window.setMinSize(NSSize::new(480.0, 320.0));
    window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    window.setBackgroundColor(Some(&rgb(BG, 1.0)));
    window.setDelegate(Some(ProtocolObject::from_ref(&*handler)));
    // The height macOS reserves for the traffic lights.
    let title_h = (window.frame().size.height - window.contentLayoutRect().size.height).max(28.0);

    let root = DimView::new(mtm, Role::None, 0);
    window.setContentView(Some(&root));

    // Frosted chrome: the desktop shows through, dimmed.
    let fx = NSVisualEffectView::new(mtm);
    fx.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
    fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    fx.setState(NSVisualEffectState::Active);
    fx.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    fx.setFrame(root.bounds());
    root.addSubview(&fx);
    let tint = NSView::new(mtm);
    set_bg(&tint, &rgb(BG, CHROME_TINT));
    tint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    tint.setFrame(root.bounds());
    root.addSubview(&tint);

    let title = label(mtm, "Dim", &font(12.0, false, true), &rgb(MUTED, 1.0));
    title.setAlignment(NSTextAlignment::Center);
    root.addSubview(&title);

    title.setHidden(true);
    let spacebar = DimView::new(mtm, Role::SpaceBar, 0);
    root.addSubview(&spacebar);
    let space_add = DimView::new(mtm, Role::SpaceAdd, 0);
    set_radius(&space_add, 6.0);
    let space_add_icon = symbol(mtm, "plus", 9.5, &rgb(MUTED, 1.0));
    space_add.addSubview(&space_add_icon);
    spacebar.addSubview(&space_add);

    let tabbar = DimView::new(mtm, Role::None, 0);
    root.addSubview(&tabbar);
    let plus = DimView::new(mtm, Role::NewTab, 0);
    set_radius(&plus, 7.0);
    let plus_icon = symbol(mtm, "plus", 11.0, &rgb(MUTED, 1.0));
    plus_icon.setFrame(rect(0.0, 0.0, 28.0, PILL_H));
    plus.addSubview(&plus_icon);
    tabbar.addSubview(&plus);

    let sidebar = NSScrollView::new(mtm);
    sidebar.setDrawsBackground(false);
    sidebar.setHasVerticalScroller(true);
    sidebar.setAutohidesScrollers(true);
    sidebar.setScrollerStyle(NSScrollerStyle::Overlay);
    sidebar.setHidden(true);
    let strip = DimView::new(mtm, Role::None, 0);
    sidebar.setDocumentView(Some(&strip));
    let side_new = DimView::new(mtm, Role::NewTab, 0);
    set_radius(&side_new, 7.0);
    let side_new_icon = symbol(mtm, "plus", 11.0, &rgb(MUTED, 1.0));
    let side_new_text = label(mtm, "New Tab", &font(12.0, false, false), &rgb(MUTED, 1.0));
    side_new.addSubview(&side_new_icon);
    side_new.addSubview(&side_new_text);
    strip.addSubview(&side_new);
    let folder_add = DimView::new(mtm, Role::FolderAdd, 0);
    set_radius(&folder_add, 5.0);
    let folder_add_icon = symbol(mtm, "folder.badge.plus", 11.0, &rgb(MUTED, 1.0));
    folder_add.addSubview(&folder_add_icon);
    folder_add.setToolTip(Some(ns_string!("New Folder")));
    let folder_add_text = label(mtm, "New Folder", &font(12.0, false, false), &rgb(MUTED, 1.0));
    folder_add.addSubview(&folder_add_text);
    // Its own row under the folders (a small button in the top tab bar).
    strip.addSubview(&folder_add);
    let folder_rule = NSView::new(mtm);
    set_bg(&folder_rule, &white(0.07));
    strip.addSubview(&folder_rule);

    let content = NSView::new(mtm);
    set_bg(&content, &rgb(BG, 1.0));
    set_radius(&content, PAGE_RADIUS);
    // Clips the page to the corners; the hairline draws on top of it.
    if let Some(layer) = content.layer() {
        layer.setMasksToBounds(true);
    }
    set_border(&content, &white(0.08), 1.0);
    root.addSubview(&content);
    let progress = NSView::new(mtm);
    set_bg(&progress, &rgb(ACCENT, 1.0));
    progress.setHidden(true);
    root.addSubview(&progress);
    // The sidebar sits above the page so it can float over it when hidden.
    let side_edge = DimView::new(mtm, Role::SideEdge, 0);
    side_edge.setHidden(true);
    root.addSubview(&side_edge);
    let side_peek = DimView::new(mtm, Role::SidePeek, 0);
    side_peek.setHidden(true);
    let peek_fx = NSVisualEffectView::new(mtm);
    // Same recipe as the rest of the chrome, so the sidebar looks the
    // same floating as docked.
    peek_fx.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
    peek_fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    peek_fx.setState(NSVisualEffectState::Active);
    peek_fx.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    // Wider than the sidebar, whose frame still decides what the mouse hits.
    let peek_shape = DimView::new(mtm, Role::None, 0);
    peek_shape.setWantsLayer(true);
    peek_shape.addSubview(&peek_fx);
    let peek_tint = NSView::new(mtm);
    set_bg(&peek_tint, &rgb(BG, CHROME_TINT));
    peek_tint.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    peek_shape.addSubview(&peek_tint);
    side_peek.addSubview(&peek_shape);
    let peek_mask = objc2_quartz_core::CAShapeLayer::new();
    let peek_line = objc2_quartz_core::CAShapeLayer::new();
    peek_line.setFillColor(None);
    peek_line.setStrokeColor(Some(&white(0.08).CGColor()));
    peek_line.setLineWidth(1.0);
    if let Some(layer) = peek_shape.layer() {
        unsafe { layer.setMask(Some(&peek_mask)) };
    }
    side_peek.setWantsLayer(true);
    if let Some(layer) = side_peek.layer() {
        layer.addSublayer(&peek_line);
    }
    root.addSubview(&side_peek);
    root.addSubview(&sidebar);
    let side_resize = DimView::new(mtm, Role::SideResize, 0);
    side_resize.setHidden(true);
    root.addSubview(&side_resize);

    let status = DimView::new(mtm, Role::None, 0);
    root.addSubview(&status);
    let back = icon_button(mtm, Role::Back, "chevron.left", 11.0, &rgb(MUTED, 1.0));
    let forward = icon_button(mtm, Role::Forward, "chevron.right", 11.0, &rgb(MUTED, 1.0));
    let reload = icon_button(mtm, Role::Reload, "arrow.clockwise", 10.5, &rgb(MUTED, 1.0));
    for b in [&back, &forward, &reload] {
        status.addSubview(&b.0);
    }
    let address = DimView::new(mtm, Role::Address, 0);
    set_radius(&address, 6.0);
    let address_text = label(mtm, "", &font(11.5, true, false), &rgb(MUTED, 1.0));
    address.addSubview(&address_text);
    status.addSubview(&address);
    let info = label(mtm, "", &font(11.0, true, false), &rgb(FAINT, 1.0));
    info.setAlignment(NSTextAlignment::Right);
    status.addSubview(&info);
    let hint = DimView::new(mtm, Role::PaletteHint, 0);
    set_radius(&hint, 6.0);
    let hint_text = label(mtm, "⌘K", &font(11.0, false, true), &rgb(MUTED, 1.0));
    hint_text.setAlignment(NSTextAlignment::Center);
    hint.addSubview(&hint_text);
    status.addSubview(&hint);

    let glass: Vec<Retained<NSView>> = vec![Retained::into_super(fx), tint.clone(), Retained::into_super(peek_fx), peek_tint];
    let ink = InkUi::new(mtm, &root, &tint, &peek_shape, glass);

    let palette = build_palette(mtm, &root, &handler);
    palette.fx.addSubview_positioned_relativeTo(&ink.cards[ink_ui::PALETTE].view, NSWindowOrderingMode::Below, Some(&palette.glass));
    let dl = build_downloads(mtm, &status);
    dl.panel.addSubview_positioned_relativeTo(&ink.cards[ink_ui::DOWNLOADS].view, NSWindowOrderingMode::Below, None);
    let ext_panel = ExtPanel::new(mtm, &ink.cards[ink_ui::EXTENSIONS].view);
    let ext_all = icon_button(mtm, Role::Extensions, "puzzlepiece.extension", 12.0, &rgb(MUTED, 1.0));
    ext_all.0.setToolTip(Some(ns_string!("Extensions")));
    status.addSubview(&ext_all.0);

    Win {
        id: window.windowNumber(),
        dir,
        private,
        ext_win: ExtWindow::new(mtm, &window, private),
        window,
        root,
        title,
        tabbar,
        plus,
        sidebar,
        strip,
        side_new,
        side_new_icon,
        side_new_text,
        peek_shape,
        peek_mask,
        peek_line,
        folder_add,
        folder_add_icon,
        folder_add_text,
        folder_rule,
        spacebar,
        space_add,
        space_add_icon,
        side_edge,
        side_peek,
        side_resize,
        ext_all,
        ext_panel,
        dl,
        content,
        progress,
        status,
        back,
        forward,
        reload,
        address,
        address_text,
        info,
        hint,
        hint_text,
        palette,
        title_h,
        folders: Vec::new(),
        folder_views: Vec::new(),
        naming: None,
        rows: Vec::new(),
        drag_origin: None,
        dragging: false,
        drag_ghost: None,
        drag_grab: (0.0, 0.0),
        ink,
        clear: false,
        spaces: Vec::new(),
        space: 0,
        space_last: HashMap::new(),
        space_chips: Vec::new(),
        drop_space: None,
        swipe: 0.0,
        swiped: false,
        last_wheel: Instant::now(),
        resizing: false,
        peeking: false,
        pills_vertical: None,
        ext_buttons: Vec::new(),
        tabs: Vec::new(),
        active: 0,
        hover_tab: None,
        closed: Vec::new(),
        notice: String::new(),
        notice_seq: 0,
        side_shown: false,
    }
}

pub fn start(mtm: MainThreadMarker, app: &NSApplication, t0: Instant) {
    // A panic is also written to the data folder: an app opened from the
    // Finder has nowhere else to show it.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let trace = std::backtrace::Backtrace::force_capture();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(store::data_dir().join("panic.log")) {
            let _ = writeln!(f, "Dim {} panic: {info}\n{trace}\n", env!("CARGO_PKG_VERSION"));
        }
        previous(info);
    }));
    let debug = std::env::var_os("DIM_DEBUG").is_some();
    let mark = |what: &str| {
        if debug {
            eprintln!("dim: {:>4} ms  {what}", t0.elapsed().as_millis());
        }
    };
    mark("start");
    let data_dir = store::data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    perms::load(&data_dir);
    let mut config = Config::load(&data_dir);
    // 220 was the old default width; this build's default is wider.
    if config.sidebar_width == 220 {
        config.sidebar_width = SIDEBAR_W;
    }
    omnibox::set_search_url(&config.search_url);
    let session = Session::load(&data_dir);
    let handler = Handler::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*handler)));
    let ext_menu = menu::install(mtm, app, &handler);

    let first = build_win(mtm, &handler, session.bounds, Some(data_dir.clone()), false);
    mark("window created");
    let mut app_state = App {
        mtm,
        handler,
        key: first.id,
        w: first,
        others: Vec::new(),
        notice_counter: 0,
        next_folder: 1,
        update: None,
        updater: None,
        settings: None,
        rules: None,
        ext_controller: extension_controller(mtm),
        extensions: Vec::new(),
        ext_popup: None,
        bridge: false,
        bridge_busy: false,
        ext_paths: Vec::new(),
        ext_items: Vec::new(),
        safari_found: Vec::new(),
        ext_menu,
        full: Vec::new(),
        full_pending: Vec::new(),
        full_expected: 0,
        full_building: false,
        downloading: HashMap::new(),
        stopped: Vec::new(),
        download_ticking: false,
        downloads: Vec::new(),
        next_id: 1,
        icons: HashMap::new(),
        globe: symbol_image("globe", 12.0),
        history: History::load(&data_dir),
        config,
        user_agent_suffix: format!("Version/{} Safari/605.1.15", safari_version()),
        ephemeral: std::env::var_os("DIM_EPHEMERAL").is_some(),
        test: std::env::var_os("DIM_TEST").is_some(),
        in_motion: false,
            ink: None,
            ink_last: Default::default(),
        data_dir,
    };

    // Tell WebKit's extension machinery about the window before any tab exists.
    unsafe { app_state.ext_controller.setDelegate(Some(ProtocolObject::from_ref(&*app_state.handler))) };
    app_state.announce_window();
    {
        // Current format, or the plain list earlier builds wrote.
        let bytes = std::fs::read(app_state.data_dir.join("downloads.json")).unwrap_or_default();
        let file = serde_json::from_slice::<DownloadsFile>(&bytes)
            .ok()
            .or_else(|| serde_json::from_slice::<Vec<(String, String)>>(&bytes).ok().map(|done| DownloadsFile { done, stopped: Vec::new() }))
            .unwrap_or_default();
        app_state.downloads = file.done.into_iter().filter(|d| std::path::Path::new(&d.1).exists()).collect();
        app_state.stopped = file.stopped;
    }
    app_state.load_rules();
    // Tests leave the updater off unless they ask for it.
    if !app_state.test || std::env::var_os("DIM_TEST_UPDATER").is_some() {
        let automatic = app_state.config.check_for_updates && std::env::var_os("DIM_NO_UPDATE_CHECK").is_none();
        app_state.updater = updater::start(&app_state.handler, automatic);
    }
    app_state.load_extensions();
    crate::native::watch();
    app_state.load_full_rules();

    // Show the window first: creating the first web view is the slowest
    // part of launch, and the chrome does not need to wait for it.
    app_state.layout();
    app_state.w.window.makeKeyAndOrderFront(None);
    if std::env::var_os("DIM_TEST").is_none() {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
    objc2_quartz_core::CATransaction::flush();
    mark("window on screen");

    // Restore the session; only the active tab loads now.
    // URLs on the command line. `-Key value` pairs are macOS defaults
    // overrides (e.g. -SUEnableAutomaticChecks NO), not addresses.
    let mut cli: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg.starts_with("--") {
            continue;
        }
        if arg.starts_with('-') {
            args.next();
            continue;
        }
        cli.push(arg);
    }
    app_state.restore_session(&cli);
    mark("tabs created");
    // Any other windows that were open last time.
    let mut saved: Vec<std::path::PathBuf> = std::fs::read_dir(app_state.data_dir.join("windows")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("session.json").is_file()).collect();
    saved.sort();
    for dir in saved {
        app_state.open_window(Some(dir), false);
    }
    app_state.focus(app_state.key);
    // The top bar drags the window, so AppKit never hands its clicks to
    // our view; watch for a double-click there ourselves.
    let monitor = RcBlock::new(|event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        crate::handler::press(ev);
        if ev.clickCount() == 2 {
            let hit = ev.window(MainThreadMarker::new().unwrap()).and_then(|w| w.contentView()).and_then(|c| unsafe { c.superview() }).and_then(|top| top.hitTest(ev.locationInWindow()));
            if hit.as_ref().and_then(|v| v.downcast_ref::<DimView>()).map(|d| d.role() == Role::SpaceBar).unwrap_or(false) {
                dispatch_to(Some(ev.windowNumber()), Event::TitleDoubleClick);
            }
        }
        event.as_ptr()
    });
    // ⌘ + a two-finger horizontal swipe switches spaces from anywhere in
    // the window, not just over the top bar. The swipe is taken away from
    // the page so it does not also scroll or go back.
    let swipe = RcBlock::new(|event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        if !ev.modifierFlags().contains(NSEventModifierFlags::Command) {
            return if glide_wheel(ev) { std::ptr::null_mut() } else { event.as_ptr() };
        }
        let (dx, dy) = (ev.scrollingDeltaX(), ev.scrollingDeltaY());
        // A mouse wheel has no gesture phases, and usually only turns up and
        // down: ⌘ + wheel steps through the spaces. Windows with nowhere to
        // go keep their event.
        if ev.phase().is_empty() && ev.momentumPhase().is_empty() {
            let window = ev.windowNumber();
            if !with_app(|app| app.has_spaces(window)).unwrap_or(false) {
                return event.as_ptr();
            }
            let dx = wheel_step(dx, dy, ev.hasPreciseScrollingDeltas());
            dispatch_to(Some(window), Event::Scroll { dx, began: false, gesture: false, momentum: false });
            return std::ptr::null_mut();
        }
        let began = ev.phase().contains(NSEventPhase::Began);
        if !began && dx.abs() < dy.abs() {
            return event.as_ptr();
        }
        dispatch_to(Some(ev.windowNumber()), Event::Scroll { dx, began, gesture: !ev.phase().is_empty(), momentum: !ev.momentumPhase().is_empty() });
        // Keep the very first event flowing (it carries no movement); the
        // sideways ones stop here.
        if dx.abs() > 0.0 && dx.abs() >= dy.abs() { std::ptr::null_mut() } else { event.as_ptr() }
    });
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::ScrollWheel, &swipe) });
    // Lives as long as the app.
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &monitor) });
    // A pressed tab is followed here rather than by its own view: a view
    // stops hearing about the pointer once it is over another window (the
    // drag preview included), which left the drag hanging.
    let follow = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        if let Some((number, id)) = crate::views::TAB_PRESS.get() {
            let done = ev.r#type() == NSEventType::LeftMouseUp;
            if done {
                crate::views::TAB_PRESS.set(None);
            }
            if let Some(window) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number) {
                // The event may be addressed to another window of ours
                // (or to none): go through screen coordinates.
                let at = ev.locationInWindow();
                let p = match ev.window(mtm) {
                    Some(w) if w.windowNumber() == number => at,
                    Some(w) => window.convertPointFromScreen(w.convertPointToScreen(at)),
                    None => window.convertPointFromScreen(at),
                };
                dispatch_to(Some(number), Event::TabDrag { id, x: p.x, y: p.y, done });
            }
        }
        event.as_ptr()
    });
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp, &follow) });
    APP.with(|a| *a.borrow_mut() = Some(app_state));
    control::serve();
}

/// A popover holding `panel`, without the arrow, which could not be colored
/// like the rest.
fn panel_popover(mtm: MainThreadMarker, panel: &DimView) -> Retained<NSPopover> {
    let controller = NSViewController::new(mtm);
    controller.setView(panel);
    let popover = NSPopover::new(mtm);
    popover.setContentViewController(Some(&controller));
    popover.setBehavior(NSPopoverBehavior::Transient);
    // No animation, like the rest of Dim: it opens and closes at once.
    popover.setAnimates(false);
    if popover.respondsToSelector(sel!(setShouldHideAnchor:)) {
        let _: () = unsafe { msg_send![&*popover, setShouldHideAnchor: true] };
    }
    popover.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    popover
}

/// The panel the extensions button opens. Its rows are made anew each time.
struct ExtPanel {
    popover: Retained<NSPopover>,
    title: Retained<NSTextField>,
    scroll: Retained<NSScrollView>,
    list: Retained<DimView>,
    /// What can be clicked, to light it up under the pointer.
    parts: RefCell<Vec<Retained<DimView>>>,
    /// The words of each row, for tests.
    said: RefCell<Vec<String>>,
}

const EXT_W: f64 = 320.0;
const EXT_ROW_H: f64 = 44.0;
const EXT_ADD_H: f64 = 30.0;

impl ExtPanel {
    fn new(mtm: MainThreadMarker, card: &NSView) -> Self {
        let panel = DimView::new(mtm, Role::None, 0);
        set_bg(&panel, &rgb(BG, 0.72));
        panel.addSubview(card);
        let title = label(mtm, "Extensions", &font(12.0, false, true), &rgb(TEXT, 1.0));
        panel.addSubview(&title);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        let list = DimView::new(mtm, Role::None, 0);
        scroll.setDocumentView(Some(&list));
        panel.addSubview(&scroll);
        ExtPanel { popover: panel_popover(mtm, &panel), title, scroll, list, parts: RefCell::default(), said: RefCell::default() }
    }
}

fn build_downloads(mtm: MainThreadMarker, status: &DimView) -> DownloadsUi {
    let (button, button_icon) = icon_button(mtm, Role::Downloads, "arrow.down.circle", 12.5, &rgb(MUTED, 1.0));
    button.setToolTip(Some(ns_string!("Downloads")));
    status.addSubview(&button);

    let panel = DimView::new(mtm, Role::None, 0);
    // Darken the popover's glass so text reads over a bright page.
    set_bg(&panel, &rgb(BG, 0.72));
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
    let popover = panel_popover(mtm, &panel);
    DownloadsUi { button, button_icon, popover, panel, title, clear, clear_text, empty, scroll, list, rows, shown: Vec::new() }
}

fn download_row(mtm: MainThreadMarker, index: usize, list: &DimView) -> DownloadRowView {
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

fn build_palette(mtm: MainThreadMarker, root: &DimView, handler: &Handler) -> PaletteUi {
    let scrim = DimView::new(mtm, Role::Scrim, 0);
    scrim.setHidden(true);
    root.addSubview(&scrim);

    // The shadow lives on an outer view so the rounded clip does not cut it.
    let panel = NSView::new(mtm);
    panel.setWantsLayer(true);
    let shadow = NSShadow::new();
    shadow.setShadowColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.55)));
    shadow.setShadowBlurRadius(40.0);
    shadow.setShadowOffset(NSSize::new(0.0, -14.0));
    panel.setShadow(Some(&shadow));
    scrim.addSubview(&panel);

    let fx = NSVisualEffectView::new(mtm);
    fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
    fx.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
    fx.setState(NSVisualEffectState::Active);
    fx.setWantsLayer(true);
    if let Some(layer) = fx.layer() {
        layer.setCornerRadius(14.0);
        layer.setCornerCurve(unsafe { objc2_quartz_core::kCACornerCurveContinuous });
        layer.setMasksToBounds(true);
        layer.setBorderColor(Some(&white(0.14).CGColor()));
        layer.setBorderWidth(1.0);
    }
    panel.addSubview(&fx);
    // A dark base under the text: over a white page the glass alone is gray.
    let base = NSView::new(mtm);
    set_bg(&base, &rgb(0x16181E, 0.86));
    base.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    base.setFrame(fx.bounds());
    fx.addSubview(&base);

    let glass = symbol(mtm, "magnifyingglass", 14.0, &rgb(MUTED, 1.0));
    fx.addSubview(&glass);
    let input = NSTextField::new(mtm);
    input.setBordered(false);
    input.setBezeled(false);
    input.setDrawsBackground(false);
    input.setFocusRingType(NSFocusRingType::None);
    input.setFont(Some(&font(16.0, false, false)));
    input.setTextColor(Some(&rgb(TEXT, 1.0)));
    unsafe { input.setDelegate(Some(ProtocolObject::from_ref(handler))) };
    if let Some(cell) = input.cell() {
        cell.setScrollable(true);
        cell.setWraps(false);
    }
    fx.addSubview(&input);
    let count = label(mtm, "", &font(12.0, true, false), &rgb(MUTED, 1.0));
    count.setAlignment(NSTextAlignment::Right);
    fx.addSubview(&count);
    let rule = NSView::new(mtm);
    set_bg(&rule, &white(0.08));
    fx.addSubview(&rule);

    let mut rows = Vec::new();
    for i in 0..ROWS {
        let row = DimView::new(mtm, Role::Row, i as u32);
        set_radius(&row, 8.0);
        let icon = label(mtm, "", &font(13.0, false, false), &rgb(MUTED, 1.0));
        icon.setAlignment(NSTextAlignment::Center);
        let title = label(mtm, "", &font(13.5, false, false), &rgb(TEXT, 1.0));
        let detail = label(mtm, "", &font(11.5, true, false), &rgb(MUTED, 1.0));
        detail.setAlignment(NSTextAlignment::Right);
        row.addSubview(&icon);
        row.addSubview(&title);
        row.addSubview(&detail);
        fx.addSubview(&row);
        rows.push(RowView { row, icon, title, detail });
    }
    PaletteUi {
        scrim,
        panel,
        fx,
        glass,
        input,
        rule,
        rows,
        open: false,
        mode: PaletteMode::All,
        items: Vec::new(),
        selected: 0,
        found: None,
        count,
        find_total: 0,
        find_index: 0,
        pointer: NSPoint::new(-1.0, -1.0),
    }
}

/// A page opened by `window.open` / target=_blank must use WebKit's config.
pub fn popup_tab(opener: usize, config: &WKWebViewConfiguration) -> Option<Retained<WKWebView>> {
    with_app(|app| {
        // The new tab belongs to the window of the page that opened it.
        app.locate(|t| Retained::as_ptr(&t.web) as usize == opener);
        let i = app.insert_tab(Some(config));
        app.activate(i);
        app.layout();
        app.w.tabs[i].web.clone()
    })
}

/// `tabs.create()` from an extension. `None` while a handler is running.
pub fn extension_tab(url: Option<String>, active: bool, config: Option<Retained<WKWebViewConfiguration>>) -> Option<Retained<objc2::runtime::ProtocolObject<dyn WKWebExtensionTab>>> {
    with_app(|app| {
        let i = app.insert_tab(config.as_deref());
        if let Some(url) = &url {
            app.load(i, url);
        }
        if active {
            app.activate(i);
        }
        app.layout();
        ExtTab::proto(&app.w.tabs[i].ext)
    })
}

pub fn shutdown() {
    with_app(|app| {
        app.close_ink();
        app.each_win(|a| a.save_session());
        app.history.save();
        ink_ui::finish_writing();
    });
    control::remove_socket();
}

impl App {
    // ---- tabs -----------------------------------------------------------

    fn configuration(&self) -> Retained<WKWebViewConfiguration> {
        let config = unsafe { WKWebViewConfiguration::new(self.mtm) };
        unsafe {
            config.setApplicationNameForUserAgent(Some(&ns(&self.user_agent_suffix)));
            if self.ephemeral || self.w.private {
                config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(self.mtm));
            } else {
                config.setWebsiteDataStore(&data_store(self.mtm));
            }
            config.setWebExtensionController(Some(&self.ext_controller));
            let controller = config.userContentController();
            for list in self.active_rules() {
                controller.addContentRuleList(&list);
            }
            let prefs = config.preferences();
            prefs.setElementFullscreenEnabled(true);
            // Web Inspector (right-click → Inspect Element, or ⌥⌘I).
            let _: () = msg_send![&*prefs, setValue: &*NSNumber::new_bool(true), forKey: ns_string!("developerExtrasEnabled")];
            full_frame_rate(&prefs);
            // One pool for all tabs. Each would otherwise get its own, and
            // could not use the process WebKit warms up for the next page.
            thread_local! {
                static POOL: std::cell::OnceCell<Retained<AnyObject>> = const { std::cell::OnceCell::new() };
            }
            POOL.with(|pool| {
                let pool = pool.get_or_init(|| msg_send![&*config, processPool]);
                let _: () = msg_send![&*config, setProcessPool: &**pool];
            });
        }
        config
    }

    /// Create a tab at the end (not yet active). Returns its index.
    fn insert_tab(&mut self, config: Option<&WKWebViewConfiguration>) -> usize {
        let mtm = self.mtm;
        let id = self.next_id;
        self.next_id += 1;
        let own;
        let config = match config {
            Some(c) => c,
            None => {
                own = self.configuration();
                &own
            }
        };
        let web = unsafe { WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), self.w.content.bounds(), config) };
        unsafe {
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*self.handler)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(&*self.handler)));
            web.setAllowsBackForwardNavigationGestures(true);
            web.setAllowsMagnification(true);
            web.setInspectable(true);
            if self.test && web.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
                let _: () = msg_send![&*web, _setWindowOcclusionDetectionEnabled: false];
            }
            web.setUnderPageBackgroundColor(Some(&rgb(BG, 1.0)));
            for key in ["title", "URL", "estimatedProgress", "loading"] {
                web.addObserver_forKeyPath_options_context(&self.handler, &ns(key), NSKeyValueObservingOptions::New, id as usize as *mut c_void);
            }
        }
        web.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);

        let pill = DimView::new(mtm, Role::Tab, id);
        set_radius(&pill, 7.0);
        let icon = NSImageView::new(mtm);
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        icon.setImage(self.globe.as_deref());
        icon.setContentTintColor(Some(&self.tone(FAINT)));
        let title = label(mtm, "New Tab", &font(12.0, false, false), &self.tone(MUTED));
        let hint = label(mtm, "", &font(10.5, false, true), &self.tone(FAINT));
        hint.setAlignment(NSTextAlignment::Center);
        let close = DimView::new(mtm, Role::TabClose, id);
        set_radius(&close, 5.0);
        let close_icon = symbol(mtm, "xmark", 8.5, &self.tone(MUTED));
        close_icon.setFrame(rect(0.0, 0.0, 18.0, 18.0));
        close.addSubview(&close_icon);
        close.setHidden(true);
        pill.addSubview(&icon);
        pill.addSubview(&title);
        pill.addSubview(&hint);
        pill.addSubview(&close);
        if self.config.vertical_tabs {
            self.w.strip.addSubview(&pill);
        } else {
            self.w.tabbar.addSubview(&pill);
        }

        let ext_tab = ExtTab::new(mtm, id, &web);
        self.w.tabs.push(Tab {
            id,
            ext: ext_tab.clone(),
            web,
            title: String::new(),
            url: String::new(),
            loading: false,
            progress: 0.0,
            started: None,
            load_ms: None,
            icon_url: String::new(),
            pending: None,
            failed: None,
            cert_host: None,
            internal: None,
            clear: false,
            zoom: 1.0,
            blocked: 0,
            space: self.w.space,
            folder: None,
            home: None,
            home_title: None,
            view: TabView { pill, icon, title, hint, close, close_icon },
        });
        self.sync_ext();
        unsafe { self.ext_controller.didOpenTab(&ExtTab::proto(&ext_tab)) };
        self.w.tabs.len() - 1
    }

    /// Open a tab. `restored` tabs keep their URL unloaded until shown.
    fn add_tab(&mut self, url: Option<&str>, restored: Option<(String, String)>, background: bool) -> usize {
        let i = self.insert_tab(None);
        if let Some((url, title)) = restored {
            self.w.tabs[i].title = title;
            self.w.tabs[i].url = url.clone();
            self.w.tabs[i].pending = Some(url);
            // Stays unloaded until the user (or session restore) shows it.
            return i;
        } else if let Some(url) = url {
            self.load(i, url);
        }
        if !background || self.w.tabs.len() == 1 {
            self.activate(i);
        }
        i
    }

    fn load(&mut self, i: usize, url: &str) {
        if url == "dim://history" {
            return self.show_history(i);
        }
        if self.w.tabs.get(i).map(|t| leaves_extension(&t.web, url)).unwrap_or(false) {
            self.add_tab(Some(url), None, false);
            return self.layout();
        }
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.pending = None;
        tab.failed = None;
        tab.cert_host = None;
        tab.internal = None;
        tab.url = url.to_string();
        if let Some(u) = NSURL::URLWithString(&ns(url)) {
            unsafe { tab.web.loadRequest(&NSURLRequest::requestWithURL(&u)) };
        }
    }

    fn activate(&mut self, i: usize) {
        if i >= self.w.tabs.len() {
            return;
        }
        if let Some(old) = self.w.tabs.get(self.w.active) {
            if self.w.active != i {
                old.web.removeFromSuperview();
            }
        }
        let previous = self.w.tabs.get(self.w.active).filter(|_| self.w.active != i).map(|t| ExtTab::proto(&t.ext));
        self.w.active = i;
        self.w.space = self.w.tabs[i].space;
        self.w.space_last.insert(self.w.space, self.w.tabs[i].id);
        self.sync_ext();
        unsafe { self.ext_controller.didActivateTab_previousActiveTab(&ExtTab::proto(&self.w.tabs[i].ext), previous.as_deref()) };
        if let Some(url) = self.w.tabs[i].pending.take() {
            self.load(i, &url);
        }
        let web = self.w.tabs[i].web.clone();
        web.setFrame(self.w.content.bounds());
        if unsafe { web.superview() }.is_none() {
            self.w.content.addSubview(&web);
        }
        if !self.w.palette.open {
            self.w.window.makeFirstResponder(Some(&web));
        }
        self.refresh();
    }

    /// Close a tab. One kept in a folder goes to sleep first and stays;
    /// closing it again while it sleeps (or when it has no page to come back
    /// to) takes it out for good.
    fn close_tab(&mut self, i: usize) {
        let sleeps = |t: &Tab| t.folder.is_some() && t.pending.is_none() && !t.url.is_empty() && t.internal.is_none();
        if self.w.tabs.get(i).map(sleeps).unwrap_or(false) {
            self.sleep_tab(i);
        } else {
            self.remove_tab(i);
        }
    }

    /// Unload a folder tab back to its kept address.
    /// Put a tab to sleep: its page is dropped and it reloads its address
    /// (a folder tab: the address it was kept at) when next shown.
    fn unload(&mut self, i: usize) {
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        if tab.pending.is_some() || tab.url.is_empty() || tab.internal.is_some() {
            return;
        }
        let home = tab.home.clone().unwrap_or_else(|| tab.url.clone());
        tab.pending = Some(home.clone());
        tab.url = home;
        if let Some(title) = &tab.home_title {
            tab.title = title.clone();
        }
        tab.loading = false;
        tab.progress = 0.0;
        tab.blocked = 0;
        unsafe {
            tab.web.stopLoading();
            tab.web.loadHTMLString_baseURL(ns_string!(""), None);
        }
        tab.web.removeFromSuperview();
    }

    fn sleep_tab(&mut self, i: usize) {
        self.unload(i);
        if i == self.w.active {
            let space = self.w.tabs[i].space;
            let awake = |t: &Tab| t.space == space && t.pending.is_none();
            let next = (i + 1..self.w.tabs.len()).chain(0..i).find(|&t| awake(&self.w.tabs[t]));
            match next {
                Some(t) => self.activate(t),
                None => {
                    let t = self.insert_tab(None);
                    self.activate(t);
                    self.show_start_page();
                }
            }
        }
        self.layout();
        self.save_session();
    }

    fn remove_tab(&mut self, i: usize) {
        if i >= self.w.tabs.len() {
            return;
        }
        let tab = self.w.tabs.remove(i);
        if !tab.url.is_empty() && !tab.url.starts_with("about:") {
            self.w.closed.push(tab.url.clone());
        }
        unsafe {
            for key in ["title", "URL", "estimatedProgress", "loading"] {
                tab.web.removeObserver_forKeyPath(&self.handler, &ns(key));
            }
            tab.web.setNavigationDelegate(None);
            tab.web.setUIDelegate(None);
        }
        tab.web.removeFromSuperview();
        tab.view.pill.removeFromSuperview();
        self.sync_ext();
        unsafe { self.ext_controller.didCloseTab_windowIsClosing(&ExtTab::proto(&tab.ext), self.w.tabs.is_empty()) };
        if self.w.hover_tab == Some(tab.id) {
            self.w.hover_tab = None;
        }
        self.after_tab_left(i, tab.space);
    }

    /// The tab that was at index `i` (in `space`) has gone, closed or moved
    /// away: pick what to show now, or close the window if it was the last.
    fn after_tab_left(&mut self, i: usize, space: usize) {
        if self.w.tabs.is_empty() {
            self.save_session();
            self.w.window.close();
            return;
        }
        let was_active = i == self.w.active;
        let current = if i < self.w.active { self.w.active - 1 } else { self.w.active.min(self.w.tabs.len() - 1) };
        // The old active view is gone or unchanged; force a clean activate.
        self.w.active = usize::MAX;
        if !was_active {
            self.activate(current);
        } else {
            // Stay in this space: the neighbour to the right, else the left.
            let here: Vec<usize> = (0..self.w.tabs.len()).filter(|&t| self.w.tabs[t].space == space).collect();
            match here.iter().copied().find(|&t| t >= i).or(here.last().copied()) {
                Some(next) => self.activate(next),
                None => {
                    // Last tab of the space: leave a fresh one in its place.
                    self.w.space = space;
                    let t = self.insert_tab(None);
                    self.activate(t);
                    self.show_start_page();
                }
            }
        }
        self.layout();
    }

    /// Move a tab to another space of this window. You stay where you are.
    fn move_tab_to_space(&mut self, i: usize, space: usize) {
        if i >= self.w.tabs.len() || space >= self.w.spaces.len() || self.w.tabs[i].space == space {
            return;
        }
        let from = self.w.tabs[i].space;
        let name = self.w.spaces[space].name.clone();
        let tab = &mut self.w.tabs[i];
        tab.space = space;
        tab.folder = None;
        tab.home = None;
        tab.home_title = None;
        tab.web.removeFromSuperview();
        if i == self.w.active {
            // Something else in the space left behind takes its place.
            let here: Vec<usize> = (0..self.w.tabs.len()).filter(|&t| self.w.tabs[t].space == from).collect();
            self.w.active = usize::MAX;
            match here.iter().copied().find(|&t| t > i).or(here.last().copied()) {
                Some(next) => self.activate(next),
                None => {
                    self.w.space = from;
                    let t = self.insert_tab(None);
                    self.activate(t);
                    self.show_start_page();
                }
            }
        }
        self.w.space_last.insert(space, self.w.tabs[i].id);
        self.animated(|a| a.layout());
        self.set_notice(&format!("moved to {name}"));
        self.save_session();
    }

    /// Move a tab to another window (`None`: a new one) and go there.
    fn move_tab_to_window(&mut self, i: usize, target: Option<isize>) {
        if i >= self.w.tabs.len() || target == Some(self.w.id) {
            return;
        }
        let source = self.w.id;
        // A private tab must not surface in an ordinary window, or the
        // other way round: their site data is kept apart.
        let private = match target {
            Some(id) => match self.others.iter().find(|w| w.id == id) {
                Some(w) => w.private,
                None => return,
            },
            None => self.w.private,
        };
        if private != self.w.private {
            self.set_notice("tabs cannot move between private and ordinary windows");
            return;
        }
        let space = self.w.tabs[i].space;
        let mut tab = self.w.tabs.remove(i);
        tab.web.removeFromSuperview();
        tab.view.pill.removeFromSuperview();
        tab.view.pill.setAlphaValue(1.0);
        if self.w.hover_tab == Some(tab.id) {
            self.w.hover_tab = None;
        }
        self.sync_ext();
        unsafe { self.ext_controller.didCloseTab_windowIsClosing(&ExtTab::proto(&tab.ext), false) };
        // Open the destination first if it is new, so the source is never
        // the last window when it loses its last tab.
        let dest = match target {
            Some(id) => id,
            None => {
                self.open_window(None, private);
                self.w.id
            }
        };
        self.focus(source);
        self.after_tab_left(i, space);
        self.save_session();
        self.focus(dest);
        // A window made for this tab starts with a blank one: drop it.
        let fresh = target.is_none();
        tab.space = self.w.space;
        tab.folder = None;
        tab.home = None;
        tab.home_title = None;
        let id = tab.id;
        let parent: &NSView = if self.config.vertical_tabs { &self.w.strip } else { &self.w.tabbar };
        parent.addSubview(&tab.view.pill);
        self.w.tabs.push(tab);
        self.sync_ext();
        if let Some(t) = self.index_of(id) {
            unsafe { self.ext_controller.didOpenTab(&ExtTab::proto(&self.w.tabs[t].ext)) };
            self.activate(t);
        }
        if fresh {
            if let Some(blank) = self.w.tabs.iter().position(|t| t.id != id && t.url.is_empty() && t.pending.is_none()) {
                self.remove_tab(blank);
            }
        }
        self.layout();
        self.w.window.makeKeyAndOrderFront(None);
        self.key = self.w.id;
        self.save_session();
    }

    /// Keep the extension-facing window in step with the tab list.
    fn sync_ext(&self) {
        self.w.ext_win.sync(self.w.tabs.iter().map(|t| t.ext.clone()).collect(), self.w.active.min(self.w.tabs.len().saturating_sub(1)));
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.w.tabs.iter().position(|t| t.id == id)
    }

    fn index_of_web(&self, ptr: usize) -> Option<usize> {
        self.w.tabs.iter().position(|t| Retained::as_ptr(&t.web) as usize == ptr)
    }

    /// The new-tab page: a search box and the sites visited most.
    fn show_start_page(&mut self) {
        let sites = self.top_sites(8);
        let html = pages::start(&sites, self.w.private);
        let active = self.w.active;
        let Some(tab) = self.w.tabs.get_mut(active) else { return };
        tab.internal = Some("start");
        unsafe { tab.web.loadHTMLString_baseURL(&ns(&html), None) };
    }

    /// The sites visited most, one per host: (name, address).
    fn top_sites(&self, max: usize) -> Vec<(String, String)> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut hosts: HashMap<String, (f64, String)> = HashMap::new();
        for v in self.history.entries() {
            let Some((scheme, _)) = v.url.split_once("://") else { continue };
            // Host with its port, so a local server keeps working.
            let host = v.url[scheme.len() + 3..].split(['/', '?', '#']).next().unwrap_or("").to_string();
            if host.is_empty() || host.contains('@') || !(scheme == "https" || scheme == "http") {
                continue;
            }
            let e = hosts.entry(host.clone()).or_insert((0.0, format!("{scheme}://{host}/")));
            e.0 += v.rank(now);
        }
        let mut ranked: Vec<(String, (f64, String))> = hosts.into_iter().collect();
        ranked.sort_by(|a, b| b.1 .0.partial_cmp(&a.1 .0).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        ranked.into_iter().take(max).map(|(host, (_, url))| (host.trim_start_matches("www.").to_string(), url)).collect()
    }

    /// The first-run tour, in tab `i`. `fresh` is the very first launch.
    fn show_welcome(&mut self, i: usize, fresh: bool) {
        let state = pages::Welcome {
            fresh: fresh && self.w.spaces[self.w.space].ink.is_none(),
            vertical: self.config.vertical_tabs,
            open: self.config.sidebar_visible,
            block: self.config.block_trackers,
            engine: settings::ENGINES.iter().position(|e| e.1 == self.config.search_url).map_or(-1, |i| i as i32),
            engines: settings::ENGINES.iter().map(|e| e.0).collect(),
            inks: ink_ui::MOODS.iter().map(|(name, back, dyes)| {
                let mut colors: Vec<String> = dyes[..3].iter().map(|d| format!("#{:06x}", crate::ink::DYES[*d])).collect();
                colors.push(format!("#{back:06x}"));
                (*name, colors)
            }).collect(),
            ink: if self.w.spaces[self.w.space].ink.is_some() { -2 } else if fresh { 0 } else { -1 },
            tone: self.tone_name(),
            is_default: settings::is_default_browser(),
        };
        let html = pages::welcome(&state);
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.internal = Some("welcome");
        tab.pending = None;
        tab.failed = None;
        tab.url.clear();
        tab.title = "Welcome to Dim".to_string();
        unsafe { tab.web.loadHTMLString_baseURL(&ns(&html), None) };
        self.refresh();
    }

    /// The tour's page is clear, for the ink behind it; every other page
    /// has Dim's dark background.
    fn sync_clear(&mut self) {
        let Some(tab) = self.w.tabs.get_mut(self.w.active) else { return };
        let clear = tab.internal == Some("welcome");
        if tab.clear != clear {
            tab.clear = clear;
            let solid = NSNumber::new_bool(!clear);
            let _: () = unsafe { msg_send![&*tab.web, setValue: &*solid, forKey: ns_string!("drawsBackground")] };
        }
        if self.w.clear != clear {
            self.w.clear = clear;
            self.ink_layout();
            set_bg(&self.w.content, &rgb(BG, if clear { 0.0 } else { 1.0 }));
            set_border(&self.w.content, &white(if clear { 0.0 } else { 0.08 }), 1.0);
        }
    }

    /// Tell a tour on screen whether the ink behind it is dark or bright.
    fn tell_tour(&self) {
        self.tour_js(&format!("tone('{}')", self.tone_name()));
    }

    fn tour_js(&self, js: &str) {
        if let Some(tab) = self.w.tabs.get(self.w.active).filter(|t| t.internal == Some("welcome")) {
            unsafe { tab.web.evaluateJavaScript_completionHandler(&ns(js), None) };
        }
    }

    /// The default browser may have changed: macOS asks first, so this looks
    /// again once Dim is back in front.
    fn sync_default(&self) {
        self.tour_js(&format!("isDefault({})", settings::is_default_browser()));
        if let Some(ui) = &self.settings {
            ui.sync_default();
        }
    }

    /// A `dim://` link from the start page or the tour.
    fn internal_link(&mut self, i: usize, link: &str) {
        match (self.w.tabs[i].internal, link) {
            (Some("start"), l) if l.starts_with("dim://go?q=") => {
                let typed = pages::percent_decode(&l["dim://go?q=".len()..]);
                let url = omnibox::classify(&typed).to_url();
                self.load(i, &url);
                self.refresh();
            }
            (Some("welcome"), "dim://welcome-set?tabs=top") | (Some("welcome"), "dim://welcome-set?tabs=sidebar") => {
                self.config.vertical_tabs = link.ends_with("sidebar");
                self.config.sidebar_visible = true;
                self.config_changed();
            }
            (Some("welcome"), "dim://welcome-set?sidebar=open") | (Some("welcome"), "dim://welcome-set?sidebar=hidden") => {
                self.config.sidebar_visible = link.ends_with("open");
                self.config_changed();
            }
            (Some("welcome"), "dim://welcome-set?block=on") | (Some("welcome"), "dim://welcome-set?block=off") => {
                self.config.block_trackers = link.ends_with("on");
                self.apply_rules();
                self.config_changed();
            }
            (Some("welcome"), "dim://welcome-default") => self.handle(Event::MakeDefault),
            (Some("welcome"), "dim://welcome-hello") => {
                if self.w.active == i && self.w.spaces[self.w.space].ink.is_none() && self.ink.is_none() {
                    self.tour_ink(0);
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-ink?") && self.w.active == i => {
                match l["dim://welcome-ink?".len()..].parse::<usize>() {
                    Ok(mood) => self.tour_ink(mood),
                    Err(_) => self.remove_ink(self.w.space),
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-drop?") && self.w.active == i => {
                let at: Vec<f64> = l["dim://welcome-drop?".len()..].split(',').filter_map(|n| n.parse().ok()).collect();
                if let [x, y] = at[..] {
                    let page = self.w.content.frame().origin;
                    self.tour_drop(page.x + x, page.y + y);
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-set?search=") => {
                let engine = l["dim://welcome-set?search=".len()..].parse::<usize>().ok().and_then(|k| settings::ENGINES.get(k));
                if let Some(engine) = engine {
                    self.config.search_url = engine.1.to_string();
                    omnibox::set_search_url(engine.1);
                    self.config_changed();
                }
            }
            (Some("welcome"), "dim://welcome-done") | (Some("welcome"), "dim://welcome-done?plain") => {
                if self.w.active == i {
                    if link.ends_with("plain") {
                        self.remove_ink(self.w.space);
                    }
                    self.w.tabs[i].title = "New Tab".to_string();
                    self.show_start_page();
                    self.refresh();
                }
            }
            _ => {}
        }
    }

    /// Save the settings and let every window (and Settings) follow.
    fn config_changed(&mut self) {
        self.config.save(&self.data_dir);
        self.each_win(|a| {
            a.w.peeking = false;
            a.animated(|b| b.layout());
        });
    }

    // ---- events ---------------------------------------------------------

    // ---- motion ----------------------------------------------------------

    /// Animations are on unless the user or the system says otherwise.
    /// Tests run without them so that what they read has settled
    /// (`DIM_MOTION=1` turns them on there).
    fn motion(&self) -> bool {
        if self.test && std::env::var_os("DIM_MOTION").is_none() {
            return false;
        }
        self.config.motion && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }

    /// Run `f` with its layout changes animated: one duration and one
    /// ease-out curve everywhere, so everything moves the same way.
    fn animated(&mut self, f: impl FnOnce(&mut App)) {
        if !self.motion() || self.in_motion {
            return f(self);
        }
        NSAnimationContext::beginGrouping();
        let ctx = NSAnimationContext::currentContext();
        ctx.setDuration(MOTION);
        ctx.setAllowsImplicitAnimation(true);
        ctx.setTimingFunction(Some(&objc2_quartz_core::CAMediaTimingFunction::functionWithName(unsafe { objc2_quartz_core::kCAMediaTimingFunctionEaseOut })));
        self.in_motion = true;
        f(self);
        self.in_motion = false;
        NSAnimationContext::endGrouping();
    }

    /// Bring a view in from `dx` points to the side of where it now is,
    /// optionally fading up from clear. The view is already in its final
    /// place; only what is drawn moves.
    fn glide(view: &NSView, dx: f64, fade: bool) {
        let Some(layer) = view.layer() else { return };
        let ease = objc2_quartz_core::CAMediaTimingFunction::functionWithName(unsafe { objc2_quartz_core::kCAMediaTimingFunctionEaseOut });
        let mut moves: Vec<(&str, f64, f64)> = Vec::new();
        if dx != 0.0 {
            moves.push(("transform.translation.x", dx, 0.0));
        }
        if fade {
            moves.push(("opacity", 0.0, 1.0));
        }
        for (path, from, to) in moves {
            let anim = objc2_quartz_core::CABasicAnimation::animationWithKeyPath(Some(&ns(path)));
            unsafe {
                anim.setFromValue(Some(&NSNumber::new_f64(from)));
                anim.setToValue(Some(&NSNumber::new_f64(to)));
            }
            anim.setDuration(MOTION);
            anim.setTimingFunction(Some(&ease));
            layer.addAnimation_forKey(&anim, Some(&ns(&format!("dim-{path}"))));
        }
    }

    /// A light tap on the trackpad (felt only while a finger is on it), for
    /// swipes and drags. Not for clicks: the trackpad clicks by itself then,
    /// and the two clash.
    fn tap(&self, pattern: NSHapticFeedbackPattern) {
        if self.motion() {
            NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(pattern, NSHapticFeedbackPerformanceTime::Now);
        }
    }

    // ---- windows ---------------------------------------------------------

    /// Fill the current window from its saved session (or a start page).
    /// Only the active tab loads now; `cli` are addresses to open as well.
    fn restore_session(&mut self, cli: &[String]) {
        let dir = self.w.dir.clone();
        let session = dir.as_ref().map(|d| Session::load(d)).unwrap_or_default();
        let saved: SpacesFile = dir.as_ref().and_then(|d| std::fs::read(d.join("spaces.json")).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        self.w.spaces = saved.spaces.clone();
        if self.w.spaces.is_empty() {
            self.w.spaces.push(SpaceDef { name: "Home".into(), color: SPACE_COLORS[0].1, ink: None });
        }
        self.w.space = saved.active.min(self.w.spaces.len() - 1);
        self.rebuild_space_chips();
        for (i, url) in session.urls.iter().enumerate() {
            let title = session.titles.get(i).cloned().unwrap_or_default();
            let t = self.add_tab(None, Some((url.clone(), title)), true);
            self.w.tabs[t].space = saved.tab_spaces.get(i).copied().unwrap_or(0).min(self.w.spaces.len() - 1);
            let folder = saved.tab_folders.get(i).copied().flatten().filter(|f| saved.folders.iter().any(|d| d.id == *f));
            self.w.tabs[t].folder = folder;
            self.w.tabs[t].home = folder.and(saved.tab_homes.get(i).cloned().flatten());
            if let Some(icon) = saved.tab_icons.get(i).filter(|u| !u.is_empty()) {
                self.w.tabs[t].icon_url = icon.clone();
                self.load_saved_icon(icon);
            }
        }
        self.prune_icons();
        self.w.folders = saved.folders.clone();
        self.next_folder = self.next_folder.max(self.w.folders.iter().map(|f| f.id).max().unwrap_or(0) + 1);
        self.rebuild_folder_views();
        for arg in cli {
            let url = omnibox::classify(arg).to_url();
            self.add_tab(Some(&url), None, false);
        }
        if self.w.tabs.is_empty() {
            self.add_tab(None, None, false);
            // The very first launch opens on the tour, once.
            let fresh = !self.config.onboarded && self.history.entries().is_empty() && (!self.test || std::env::var_os("DIM_TEST_WELCOME").is_some());
            if !self.config.onboarded {
                self.config.onboarded = true;
                self.config.save(&self.data_dir);
            }
            if fresh && !self.w.private {
                let i = self.w.active;
                self.show_welcome(i, true);
            } else {
                self.show_start_page();
            }
        } else if cli.is_empty() {
            let i = session.active.min(self.w.tabs.len() - 1);
            let want = self.w.space;
            self.activate(i);
            // The saved space wins if the saved tab was in another one.
            if self.w.space != want {
                self.switch_space(want);
            }
        }
        self.layout();
    }


    /// Make the window with this number the current one. False if it is
    /// not one of ours (a popover or the Settings window, say).
    fn focus(&mut self, id: isize) -> bool {
        if self.w.id == id {
            return true;
        }
        match self.others.iter().position(|w| w.id == id) {
            Some(i) => {
                std::mem::swap(&mut self.w, &mut self.others[i]);
                true
            }
            None => false,
        }
    }

    /// Run `f` with each window in turn as the current one.
    fn each_win(&mut self, mut f: impl FnMut(&mut App)) {
        f(self);
        for i in 0..self.others.len() {
            std::mem::swap(&mut self.w, &mut self.others[i]);
            f(self);
            std::mem::swap(&mut self.w, &mut self.others[i]);
        }
    }

    /// Switch to the window that holds a tab matching `found`.
    fn locate(&mut self, found: impl Fn(&Tab) -> bool) -> bool {
        if self.w.tabs.iter().any(&found) {
            return true;
        }
        match self.others.iter().position(|w| w.tabs.iter().any(&found)) {
            Some(i) => {
                std::mem::swap(&mut self.w, &mut self.others[i]);
                true
            }
            None => false,
        }
    }

    /// Send an event to the window it belongs to, then handle it.
    fn route(&mut self, window: Option<isize>, ev: Event) {
        let web = |ptr: usize| move |t: &Tab| Retained::as_ptr(&t.web) as usize == ptr;
        let tab = |id: u32| move |t: &Tab| t.id == id;
        let placed = match &ev {
            Event::Finished(p) | Event::Crashed(p) | Event::Closed(p) | Event::Blocked(p) | Event::CertProceed(p) => self.locate(web(*p)),
            Event::Internal(p, _) => self.locate(web(*p)),
            Event::Failed(p, ..) => self.locate(web(*p)),
            Event::Web(id) | Event::IconUrl(id, _) | Event::ExtActivate(id) | Event::ExtClose(id) => self.locate(tab(*id)),
            Event::TabDrag { id, .. } => self.locate(tab(*id)),
            Event::ClearNotice(seq) => {
                let seq = *seq;
                if self.w.notice_seq != seq {
                    if let Some(i) = self.others.iter().position(|w| w.notice_seq == seq) {
                        std::mem::swap(&mut self.w, &mut self.others[i]);
                    }
                }
                true
            }
            _ => window.map(|n| self.focus(n)).unwrap_or(false),
        };
        if !placed {
            // Not tied to a window of ours: it goes where the user is.
            let key = self.key;
            self.focus(key);
        }
        self.handle(ev);
    }

    /// Tell extensions about the current window.
    fn announce_window(&mut self) {
        ext::add_window(&self.w.ext_win);
        unsafe {
            self.ext_controller.didOpenWindow(&ExtWindow::proto(&self.w.ext_win));
            self.ext_controller.didFocusWindow(Some(&ExtWindow::proto(&self.w.ext_win)));
        }
    }

    /// Open another window and make it current. `dir` restores a saved one;
    /// otherwise it starts with a fresh tab.
    fn open_window(&mut self, dir: Option<std::path::PathBuf>, private: bool) {
        let restoring = dir.is_some();
        // A new ordinary window gets the first free slot under windows/.
        let dir = match (dir, private) {
            (Some(d), _) => Some(d),
            (None, true) => None,
            (None, false) => {
                let base = self.data_dir.join("windows");
                let used: Vec<std::path::PathBuf> = std::iter::once(&self.w).chain(self.others.iter()).filter_map(|w| w.dir.clone()).collect();
                (1..).map(|n| base.join(n.to_string())).find(|d| !used.contains(d))
            }
        };
        if let (Some(d), false) = (&dir, restoring) {
            // A fresh window must not inherit an old window's leftovers.
            let _ = std::fs::remove_dir_all(d);
            let _ = std::fs::create_dir_all(d);
        }
        // Offset from the window the user is in, so both stay visible.
        let f = self.w.window.frame();
        let bounds = if restoring { None } else { Some([f.origin.x as i32 + 28, f.origin.y as i32 - 28, f.size.width as i32, f.size.height as i32]) };
        let bounds = bounds.or_else(|| dir.as_ref().and_then(|d| Session::load(d).bounds));
        let win = build_win(self.mtm, &self.handler, bounds, dir, private);
        let old = std::mem::replace(&mut self.w, win);
        self.others.push(old);
        self.announce_window();
        for i in 0..self.extensions.len() {
            self.add_ext_button(i);
        }
        self.restore_session(&[]);
        self.w.window.makeKeyAndOrderFront(None);
        if !restoring {
            self.key = self.w.id;
        }
    }

    /// The current window is closing: let go of its tabs and forget it.
    fn window_closing(&mut self) {
        if self.others.is_empty() {
            // The last window: Dim is quitting, and `shutdown` saves it.
            return;
        }
        self.abandon_ink();
        while !self.w.tabs.is_empty() {
            let tab = self.w.tabs.remove(0);
            unsafe {
                for key in ["title", "URL", "estimatedProgress", "loading"] {
                    tab.web.removeObserver_forKeyPath(&self.handler, &ns(key));
                }
                tab.web.setNavigationDelegate(None);
                tab.web.setUIDelegate(None);
                self.ext_controller.didCloseTab_windowIsClosing(&ExtTab::proto(&tab.ext), true);
            }
            tab.web.removeFromSuperview();
        }
        unsafe { self.ext_controller.didCloseWindow(&ExtWindow::proto(&self.w.ext_win)) };
        ext::remove_window(&self.w.ext_win);
        // A window closed on purpose does not come back at the next launch.
        if let Some(dir) = &self.w.dir {
            if *dir == self.data_dir {
                let _ = std::fs::remove_file(dir.join("session.json"));
                let _ = std::fs::remove_file(dir.join("spaces.json"));
            } else {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        if let Some(next) = self.others.pop() {
            self.w = next;
            self.key = self.w.id;
        }
    }

    pub fn handle(&mut self, ev: Event) {
        match ev {
            Event::Focused => {
                self.key = self.w.id;
                ext::set_focused(&self.w.ext_win);
                unsafe { self.ext_controller.didFocusWindow(Some(&ExtWindow::proto(&self.w.ext_win))) };
            }
            Event::WindowClosing => self.window_closing(),
            Event::NewWindow(private) => self.open_window(None, private),
            Event::Internal(ptr, link) => {
                // Only from a tab that is showing one of Dim's own pages.
                let Some(i) = self.index_of_web(ptr) else { return };
                if self.w.tabs[i].internal != Some("history") {
                    return self.internal_link(i, &link);
                }
                if let Some(encoded) = link.strip_prefix("dim://history-forget?u=") {
                    self.history.remove(&pages::percent_decode(encoded));
                    self.show_history(i);
                } else if link.starts_with("dim://history-clear") && self.confirm("Clear all browsing history?", "This cannot be undone.", "Clear History") {
                    self.history.clear();
                    self.show_history(i);
                }
            }
            Event::Source(url, html) => {
                let i = self.insert_tab(None);
                self.activate(i);
                unsafe { self.w.tabs[i].web.loadHTMLString_baseURL(&ns(&pages::source(&url, &html)), None) };
                self.layout();
            }
            Event::DataCleared(what, reload) => {
                self.set_notice(&what);
                if let (true, Some(tab)) = (reload, self.w.tabs.get(self.w.active)) {
                    unsafe { tab.web.reload() };
                }
            }
            Event::Click(role, arg) => self.click(role, arg),
            Event::Drag(x, done) => {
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
            Event::Context(Role::Space, i) => self.space_context_menu(i as usize),
            Event::Context(role, id) => self.item_context_menu(role, id),
            Event::TabDrag { id, x, y, done } => self.tab_drag(id, x, y, done),
            Event::Scroll { dx, began, gesture, momentum } => self.space_scroll(dx, began, gesture, momentum),
            Event::SpaceMenu(tag) => self.space_menu_action(tag),
            Event::Rules(rules) => {
                self.rules = rules;
                self.apply_rules();
            }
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
            Event::ExtActivate(id) => {
                if let Some(i) = self.index_of(id) {
                    self.activate(i);
                }
            }
            Event::ExtPopup(action, ctx) => {
                let index = self.extensions.iter().position(|e| Retained::as_ptr(&e.1) == Retained::as_ptr(&ctx));
                if let (Some(i), Some(popover)) = (index, unsafe { action.popupPopover() }) {
                    let button = &self.w.ext_buttons[i].0;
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
            Event::ExtClose(id) => {
                if let Some(i) = self.index_of(id) {
                    self.close_tab(i);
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
            Event::CertProceed(ptr) => {
                // Only honoured from Dim's own certificate error page.
                if let Some(i) = self.index_of_web(ptr) {
                    if let (Some(url), Some(host)) = (self.w.tabs[i].failed.clone(), self.w.tabs[i].cert_host.clone()) {
                        CERT_OK.with(|c| c.borrow_mut().insert(host));
                        self.load(i, &url);
                    }
                }
            }
            Event::Active => self.sync_default(),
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
            Event::TitleDoubleClick => {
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
            Event::Setting(tag) if tag >= ink_ui::FIRST_TAG => self.ink_button(tag),
            Event::Setting(tag) => self.setting_changed(tag),
            Event::Ink(ev) => self.ink_event(ev),
            Event::PermissionsChanged => {
                if let Some(ui) = &self.settings {
                    ui.sync_permissions();
                }
            }
            Event::ToggleBlocker => {
                self.config.block_trackers = !self.config.block_trackers;
                self.config.save(&self.data_dir);
                self.apply_rules();
                self.set_notice(if self.config.block_trackers { "blocking on — reload to apply" } else { "blocking off — reload to apply" });
            }
            Event::Download(key, state) => match state {
                Download::Started(name, path, download) => {
                    let url = unsafe { download.originalRequest() }.and_then(|r| r.URL()).and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
                    // A restart replaces its stopped entry. (A resumed one
                    // reuses that entry's partial file, so keep the file.)
                    if self.stopped.iter().any(|s| s.url == url && s.path != path) {
                        self.forget_stopped(&url);
                    }
                    self.stopped.retain(|s| s.url != url);
                    let now = Instant::now();
                    self.downloading.insert(key, ActiveDownload { name, path, url, download, started: now, last_bytes: -1, last_at: now, speed: 0.0 });
                    self.layout();
                    self.refresh_downloads();
                    if !self.download_ticking {
                        self.download_ticking = true;
                        self.handle(Event::DownloadTick);
                    }
                }
                Download::Finished => {
                    if let Some(d) = self.downloading.remove(&key) {
                        self.set_notice(&format!("✓ {}", d.name));
                        self.downloads.retain(|e| e.1 != d.path);
                        self.downloads.insert(0, (d.name, d.path));
                        self.downloads.truncate(50);
                        self.save_downloads();
                        self.refresh_downloads();
                    }
                }
                Download::Failed(resume) => {
                    // Also arrives after a cancel, when it is already gone.
                    if let Some(d) = self.downloading.remove(&key) {
                        self.set_notice(&format!("download failed: {}", d.name));
                        self.stop_entry(d.name, d.url, d.path, resume, true);
                    }
                }
                Download::Stopped(name, url, path, resume) => self.stop_entry(name, url, path, resume, false),
            },
            Event::FindCount(text, n) => {
                if self.w.palette.open && self.w.palette.mode == PaletteMode::Find && self.palette_text() == text {
                    self.w.palette.find_total = n;
                    self.w.palette.find_index = if n > 0 { 1 } else { 0 };
                    self.show_find_count();
                }
            }
            Event::DownloadTick => {
                if self.downloading.is_empty() {
                    self.download_ticking = false;
                } else {
                    let when = dispatch2::DispatchTime::NOW.time(400_000_000);
                    let _ = dispatch2::DispatchQueue::main().after(when, || dispatch(Event::DownloadTick));
                }
                // Transfer rate, smoothed so it does not jump around.
                for d in self.downloading.values_mut() {
                    let (bytes, _) = d.bytes();
                    let dt = d.last_at.elapsed().as_secs_f64();
                    if d.last_bytes < 0 {
                        // First reading: a resumed download already has
                        // bytes, which must not count as speed.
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
                    a.refresh_downloads();
                });
            }
            Event::Middle(Role::Tab, id) => {
                if let Some(i) = self.index_of(id) {
                    self.close_tab(i);
                }
            }
            Event::Middle(..) => {}
            Event::Hover(role, arg, inside) => self.hover(role, arg, inside),
            Event::Web(id) => self.web_changed(id),
            Event::Finished(ptr) => self.finished(ptr),
            Event::Failed(ptr, url, message, code) => self.failed(ptr, url, message, code),
            Event::Crashed(ptr) => {
                if let Some(i) = self.index_of_web(ptr) {
                    self.set_notice("page crashed — reloading");
                    unsafe { self.w.tabs[i].web.reload() };
                }
            }
            Event::Closed(ptr) => {
                if let Some(i) = self.index_of_web(ptr) {
                    self.close_tab(i);
                }
            }
            Event::Layout => self.layout(),
            Event::PaletteText => self.palette_changed(),
            Event::NameText => {
                if let Some((id, field)) = &self.w.naming {
                    if let Some(fi) = self.w.folders.iter().position(|f| f.id == *id) {
                        // The hidden name keeps up: a chip on top is as wide as it.
                        set_text(&self.w.folder_views[fi].name, &field.stringValue().to_string());
                    }
                    if !self.config.vertical_tabs {
                        self.layout();
                    }
                }
            }
            Event::NameDone(id, keep) => {
                if self.w.naming.as_ref().is_some_and(|n| n.0 == id) {
                    self.finish_naming(keep);
                }
            }
            Event::PaletteKey(key) => self.palette_key(key),
            Event::Cmd(cmd) => self.run(cmd),
            Event::Open { url, background } => {
                // A link that launched Dim replaces the lone start page.
                let fresh = self.w.tabs.len() == 1 && self.w.tabs[0].url.is_empty() && self.w.tabs[0].pending.is_none();
                if fresh && !background {
                    self.load(0, &url);
                    self.refresh();
                } else {
                    self.add_tab(Some(&url), None, background);
                    self.layout();
                }
            }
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

    fn click(&mut self, role: Role, arg: u32) {
        match role {
            Role::Tab => {
                // Only a tab of the space on show: a press that lands on a
                // tab just moved elsewhere must not pull its page back.
                if let Some(i) = self.index_of(arg).filter(|&i| self.w.tabs[i].space == self.w.space) {
                    self.activate(i);
                }
            }
            Role::TabClose => {
                if let Some(i) = self.index_of(arg) {
                    self.close_tab(i);
                }
            }
            Role::NewTab => self.run(Command::Palette(PaletteMode::NewTab)),
            Role::Back => self.run(Command::Back),
            Role::Forward => self.run(Command::Forward),
            Role::Reload => {
                let loading = self.w.tabs.get(self.w.active).map(|t| t.loading).unwrap_or(false);
                self.run(if loading { Command::Stop } else { Command::Reload });
            }
            Role::Address => self.run(Command::Palette(PaletteMode::Navigate)),
            Role::PaletteHint => self.run(Command::Palette(PaletteMode::All)),
            Role::Scrim => self.close_palette(),
            Role::Space => self.switch_space(arg as usize),
            Role::SpaceAdd => self.new_space(""),
            Role::SpaceBar | Role::SideResize => {}
            Role::Downloads => self.toggle_downloads(),
            Role::Extensions => self.toggle_ext_panel(),
            Role::ExtSwitch => self.ext_menu_action(((arg as isize) << 8) | 1),
            Role::ExtRemove => {
                let Some(item) = self.ext_items.get(arg as usize) else { return };
                let name = self.ext_name(&item.path);
                if self.confirm(&format!("Remove “{name}”?"), "You can add it again later.", "Remove") {
                    self.ext_menu_action(((arg as isize) << 8) | 2);
                }
            }
            Role::ExtAdd => {
                self.w.ext_panel.popover.close();
                self.ext_menu_action(arg as isize);
            }
            Role::ExtRow => {
                // The same as its button in the bar.
                let running = self.ext_items.get(arg as usize).and_then(|item| self.ext_paths.iter().position(|p| *p == item.path));
                if let Some(i) = running {
                    self.w.ext_panel.popover.close();
                    self.click(Role::ExtAction, i as u32);
                }
            }
            Role::DownloadAction => self.download_action(arg as usize),
            Role::DownloadsClear => {
                self.downloads.clear();
                for old in self.stopped.drain(..) {
                    let _ = std::fs::remove_file(&old.path);
                }
                self.save_downloads();
                self.layout();
                self.refresh_downloads();
            }
            Role::Folder => {
                if let Some(f) = self.w.folders.iter_mut().find(|f| f.id == arg) {
                    f.open = !f.open;
                    self.layout();
                    self.save_session();
                }
            }
            Role::FolderAdd => {
                let id = self.new_folder("");
                self.name_folder(id);
            }
            Role::ExtAction => {
                if let Some((_, ctx)) = self.extensions.get(arg as usize) {
                    let tab = self.w.tabs.get(self.w.active).map(|t| ExtTab::proto(&t.ext));
                    unsafe { ctx.performActionForTab(tab.as_deref()) };
                }
            }
            Role::Row => {
                self.w.palette.selected = arg as usize;
                self.palette_key(Key::Enter(false));
            }
            Role::None | Role::SideEdge | Role::SidePeek => {}
        }
    }

    fn hover(&mut self, role: Role, arg: u32, inside: bool) {
        match role {
            Role::Tab => {
                self.w.hover_tab = if inside { Some(arg) } else if self.w.hover_tab == Some(arg) { None } else { self.w.hover_tab };
                self.paint_tabs();
            }
            Role::TabClose => {
                if let Some(i) = self.index_of(arg) {
                    let active = i == self.w.active;
                    set_bg(&self.w.tabs[i].view.close, &*if active && self.w.ink.tone.is_some() { rgb(0, if inside { 0.1 } else { 0.0 }) } else { self.wash(if inside { 0.16 } else { 0.0 }) });
                    self.w.tabs[i].view.close_icon.setContentTintColor(Some(&self.tab_tone(active, if inside { TEXT } else { MUTED })));
                }
            }
            Role::NewTab => {
                set_bg(&self.w.plus, &self.wash(if inside { 0.08 } else { 0.0 }));
                set_bg(&self.w.side_new, &self.wash(if inside { 0.06 } else { 0.0 }));
            }
            Role::Back => set_bg(&self.w.back.0, &self.wash(if inside { 0.08 } else { 0.0 })),
            Role::Forward => set_bg(&self.w.forward.0, &self.wash(if inside { 0.08 } else { 0.0 })),
            Role::Reload => set_bg(&self.w.reload.0, &self.wash(if inside { 0.08 } else { 0.0 })),
            Role::SpaceBar => {}
            Role::Folder => {
                if let Some(fi) = self.w.folders.iter().position(|f| f.id == arg) {
                    set_bg(&self.w.folder_views[fi].row, &self.wash(if inside { 0.05 } else { 0.0 }));
                }
            }
            Role::FolderAdd => set_bg(&self.w.folder_add, &self.wash(if inside { 0.12 } else { 0.0 })),
            Role::Downloads => set_bg(&self.w.dl.button, &self.wash(if inside { 0.10 } else { 0.0 })),
            Role::Extensions => set_bg(&self.w.ext_all.0, &self.wash(if inside { 0.10 } else { 0.0 })),
            Role::ExtRow | Role::ExtRemove | Role::ExtAdd => {
                if let Some(v) = self.w.ext_panel.parts.borrow().iter().find(|v| v.role() == role && v.arg() == arg) {
                    set_bg(v, &self.wash(if !inside { 0.0 } else if role == Role::ExtRemove { 0.12 } else { 0.06 }));
                }
            }
            Role::DownloadsClear => set_bg(&self.w.dl.clear, &self.wash(if inside { 0.10 } else { 0.0 })),
            Role::DownloadAction => {
                if let Some(v) = self.w.dl.rows.get(arg as usize) {
                    set_bg(&v.button, &self.wash(if inside { 0.12 } else { 0.0 }));
                }
            }
            Role::SpaceAdd => set_bg(&self.w.space_add, &self.wash(if inside { 0.12 } else { 0.0 })),
            Role::SideEdge if inside => {
                self.w.peeking = true;
                self.animated(|a| a.layout());
            }
            Role::SidePeek if !inside && self.w.peeking && !self.w.resizing && self.w.naming.is_none() => {
                self.w.peeking = false;
                self.animated(|a| a.layout());
            }
            Role::ExtAction => {
                if let Some(b) = self.w.ext_buttons.get(arg as usize) {
                    set_bg(&b.0, &self.wash(if inside { 0.10 } else { 0.0 }));
                }
            }
            Role::Address => set_bg(&self.w.address, &self.wash(if inside { 0.05 } else { 0.0 })),
            Role::PaletteHint => set_bg(&self.w.hint, &self.wash(if inside { 0.12 } else { 0.06 })),
            Role::Row => {
                let moved = NSEvent::mouseLocation() != self.w.palette.pointer;
                if inside && moved && (arg as usize) < self.w.palette.items.len() && self.w.palette.selected != arg as usize {
                    self.w.palette.selected = arg as usize;
                    self.paint_rows();
                }
            }
            _ => {}
        }
    }

    fn web_changed(&mut self, id: u32) {
        let Some(i) = self.index_of(id) else { return };
        let tab = &mut self.w.tabs[i];
        if tab.pending.is_some() {
            return;
        }
        let (title, url, loading, progress) = unsafe {
            (
                tab.web.title().map(|s| s.to_string()).unwrap_or_default(),
                tab.web.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default(),
                tab.web.isLoading(),
                tab.web.estimatedProgress(),
            )
        };
        if loading && !tab.loading {
            tab.started = Some(Instant::now());
            tab.load_ms = None;
            tab.blocked = 0;
        }
        if !loading && tab.loading {
            tab.load_ms = tab.started.take().map(|t| t.elapsed().as_millis());
        }
        tab.loading = loading;
        tab.progress = progress;
        if tab.failed.is_none() && !url.is_empty() && url != "about:blank" {
            // A real address: no longer one of Dim's own pages.
            tab.url = url;
            tab.internal = None;
        } else if tab.failed.is_none() && tab.internal.is_none() && url == "about:blank" && !loading {
            tab.url.clear();
        }
        if tab.title != title {
            tab.title = title;
            if !tab.title.is_empty() {
                let (u, t) = (tab.url.clone(), tab.title.clone());
                self.history.set_title(&u, &t);
            }
        }
        unsafe {
            self.ext_controller.didChangeTabProperties_forTab(
                WKWebExtensionTabChangedProperties::Title | WKWebExtensionTabChangedProperties::URL | WKWebExtensionTabChangedProperties::Loading,
                &ExtTab::proto(&self.w.tabs[i].ext),
            );
        }
        self.paint_tabs();
        if i == self.w.active {
            self.refresh_status();
        }
    }

    fn finished(&mut self, ptr: usize) {
        let Some(i) = self.index_of_web(ptr) else { return };
        let (id, url, title) = (self.w.tabs[i].id, self.w.tabs[i].url.clone(), self.w.tabs[i].title.clone());
        if self.w.tabs[i].failed.is_none() && self.w.tabs[i].internal.is_none() && !self.w.private {
            self.history.record(&url, &title);
        }
        // Ask the page for its icon; WebKit has no favicon API.
        let js = "(()=>{const l=[...document.querySelectorAll('link[rel~=\"icon\"],link[rel=\"apple-touch-icon\"]')];\
            const s=l.find(x=>/32|48|64/.test(x.sizes))||l[0];\
            return s?s.href:(location.protocol.startsWith('http')?location.origin+'/favicon.ico':'')})()";
        let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
            let url = unsafe { value.as_ref() }
                .and_then(|v| v.downcast_ref::<NSString>())
                .map(|s| s.to_string())
                .unwrap_or_default();
            dispatch(Event::IconUrl(id, url));
        });
        unsafe { self.w.tabs[i].web.evaluateJavaScript_completionHandler(&ns(js), Some(&block)) };
        self.save_session();
    }

    fn failed(&mut self, ptr: usize, url: String, message: String, code: i64) {
        // -999 is "cancelled" and 102 is WebKit's "frame load interrupted":
        // both mean another navigation took over, not that this one failed.
        if code == -999 || code == 102 {
            return;
        }
        let Some(i) = self.index_of_web(ptr) else { return };
        let shown = if url.is_empty() { self.w.tabs[i].url.clone() } else { url };
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
        // Bad date, untrusted, unknown root, not yet valid.
        let cert = (-1204..=-1201).contains(&code);
        let extra = if cert {
            "<div style='margin-top:14px;max-width:460px'>This site's certificate is not trusted. On a network you don't control, someone could be intercepting the connection.</div>             <a href='dim://cert-proceed' style='margin-top:10px;color:#74a7ff;font-size:13px'>Proceed anyway (this session only)</a>"
        } else {
            ""
        };
        let html = format!(
            "<!doctype html><meta name=color-scheme content=dark><title>Can’t open page</title>\
            <style>html,body{{height:100%;margin:0;background:#0d0f12;color:#8f98a8;font:14px -apple-system,sans-serif}}\
            body{{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;text-align:center}}\
            b{{font:600 20px -apple-system;color:#e3e7ed}}code{{font:12px ui-monospace,Menlo;color:#5b6474}}</style>\
            <b>Can’t open this page</b><div>{}</div><code>{}</code>{}",
            esc(&message),
            esc(&shown),
            extra
        );
        self.w.tabs[i].cert_host = cert.then(|| host_of(&shown)).filter(|h| !h.is_empty());
        self.w.tabs[i].failed = Some(shown.clone());
        self.w.tabs[i].url = shown;
        unsafe { self.w.tabs[i].web.loadHTMLString_baseURL(&ns(&html), None) };
        self.refresh();
    }

    // ---- extensions -------------------------------------------------------

    /// Start every enabled extension from `extensions.json`.
    fn load_extensions(&mut self) {
        let dir = self.data_dir.join("extensions");
        let file = dir.join("extensions.json");
        self.ext_items = match std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Vec<ExtItem>>(&b).ok()) {
            Some(items) => items,
            None => {
                // First run with this file: adopt what earlier builds loaded
                // (folders in extensions/, paths in safari.txt).
                let mut items = Vec::new();
                for line in std::fs::read_to_string(dir.join("safari.txt")).unwrap_or_default().lines() {
                    let path = line.trim();
                    if !path.is_empty() && !path.starts_with('#') {
                        items.push(ExtItem { safari: true, path: path.to_string(), enabled: true, host: new_host(), name: String::new() });
                    }
                }
                for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    if entry.path().join("manifest.json").is_file() {
                        items.push(ExtItem { safari: false, path: entry.path().to_string_lossy().to_string(), enabled: true, host: new_host(), name: String::new() });
                    }
                }
                items
            }
        };
        self.save_ext_items();
        for item in self.ext_items.clone() {
            if item.enabled {
                if is_bridge(&item.path) {
                    crate::bridge::settle(&dir);
                    let dir = dir.clone();
                    std::thread::spawn(move || {
                        if let Err(e) = crate::bridge::fetch(&dir, false) {
                            eprintln!("dim: 1Password was not updated: {e}");
                        }
                    });
                }
                self.parse_extension(&item.path, item.safari, false);
            }
        }
        self.rebuild_ext_menu();
        // Find installed Safari extensions off the main thread.
        std::thread::Builder::new()
            .name("dim-safari-ext".into())
            .spawn(|| {
                let out = std::process::Command::new("/usr/bin/pluginkit").args(["-m", "-v", "-p", "com.apple.Safari.web-extension"]).output();
                let text = out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
                let found: Vec<String> = text.lines().filter_map(|l| l.find('/').map(|i| l[i..].trim().to_string())).filter(|p| p.ends_with(".appex")).collect();
                dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::SafariExtensions(found)));
                let bridge = crate::bridge::available();
                dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::BridgeFound(bridge)));
            })
            .ok();
    }

    fn save_ext_items(&self) {
        let dir = self.data_dir.join("extensions");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.ext_items) {
            let _ = std::fs::write(dir.join("extensions.json"), bytes);
        }
    }

    /// Read an extension from disk. `ask` means the user is adding it now
    /// and must agree to what it can access.
    fn parse_extension(&self, path: &str, safari: bool, ask: bool) {
        let key = path.to_string();
        let block = RcBlock::new(move |ext: *mut WKWebExtension, err: *mut NSError| {
            let result = match unsafe { Retained::retain(ext) } {
                Some(ext) => Ok(ext),
                None => Err(unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_default()),
            };
            dispatch(Event::ExtensionRead { path: key.clone(), safari, ask, result });
        });
        unsafe {
            if safari {
                match NSBundle::bundleWithPath(&ns(path)) {
                    Some(bundle) => WKWebExtension::extensionWithAppExtensionBundle_completionHandler(&bundle, &block, self.mtm),
                    None => eprintln!("dim: not a bundle: {path}"),
                }
            } else {
                let url = NSURL::fileURLWithPath_isDirectory(&ns(path), true);
                WKWebExtension::extensionWithResourceBaseURL_completionHandler(&url, &block, self.mtm);
            }
        }
    }

    /// What the extension asks for, in plain words, for the consent dialog.
    fn describe_access(ext: &WKWebExtension) -> String {
        unsafe {
            let patterns = ext.allRequestedMatchPatterns();
            let everywhere = patterns.iter().any(|p| p.matchesAllURLs() || p.matchesAllHosts());
            let sites = if everywhere {
                "Read and change pages on all websites".to_string()
            } else if patterns.count() == 0 {
                "No website access".to_string()
            } else {
                let mut hosts: Vec<String> = patterns.iter().filter_map(|p| p.host()).map(|h| h.to_string()).collect();
                hosts.sort();
                hosts.dedup();
                let more = hosts.len().saturating_sub(6);
                hosts.truncate(6);
                format!("Read and change pages on: {}{}", hosts.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
            };
            let mut perms: Vec<String> = ext.requestedPermissions().iter().map(|p| p.to_string()).collect();
            perms.sort();
            if perms.is_empty() { sites } else { format!("{sites}\n\nAlso: {}", perms.join(", ")) }
        }
    }

    fn extension_read(&mut self, path: String, safari: bool, ask: bool, result: Result<Retained<WKWebExtension>, String>) {
        if ask {
            let Ok(ext) = &result else {
                self.set_notice("that extension could not be read");
                return;
            };
            if self.ext_items.iter().any(|i| i.path == path) {
                return;
            }
            let name = unsafe { ext.displayName() }.map(|s| s.to_string()).unwrap_or_else(|| "this extension".into());
            let agreed = self.test || {
                let alert = NSAlert::new(self.mtm);
                alert.setMessageText(&ns(&format!("Add “{name}”?")));
                alert.setInformativeText(&ns(&format!("It will be able to:\n\n{}", Self::describe_access(ext))));
                alert.addButtonWithTitle(ns_string!("Add Extension"));
                alert.addButtonWithTitle(ns_string!("Cancel"));
                alert.runModal() == NSAlertFirstButtonReturn
            };
            if !agreed {
                return;
            }
            self.only_one_1password(&path);
            self.ext_items.push(ExtItem { safari, path: path.clone(), enabled: true, host: new_host(), name: String::new() });
            self.save_ext_items();
            if is_bridge(&path) && !self.test {
                let alert = NSAlert::new(self.mtm);
                alert.setMessageText(ns_string!("One more step, in the 1Password app"));
                alert.setInformativeText(ns_string!("Open 1Password and choose Settings > Browser > Add Browser, then pick Dim from Applications. Quit 1Password and open it again.\n\nDim can then use everything in 1Password while it is unlocked. You can take that back on the same page."));
                alert.runModal();
            }
        }
        let name = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        self.extension_parsed(name, path, result);
        self.rebuild_ext_menu();
    }

    /// 1Password's two extensions would both fill in the same fields: before
    /// one starts, switch the other off.
    fn only_one_1password(&mut self, path: &str) {
        if !is_1password(path) {
            return;
        }
        let others: Vec<String> = self.ext_items.iter().filter(|i| i.enabled && i.path != path && is_1password(&i.path)).map(|i| i.path.clone()).collect();
        for other in others {
            if let Some(item) = self.ext_items.iter_mut().find(|i| i.path == other) {
                item.enabled = false;
            }
            self.unload_extension(&other);
        }
    }

    /// Offer 1Password's extension for its Mac app, unless it is added.
    fn bridge_offer(&self) -> bool {
        self.bridge && !self.ext_items.iter().any(|i| is_bridge(&i.path))
    }

    /// An update of 1Password's extension that does not start is undone.
    fn bridge_ran(&mut self, ready: bool) {
        let dir = self.data_dir.join("extensions");
        if ready {
            return crate::bridge::started(&dir);
        }
        eprintln!("dim: 1Password's extension did not start");
        let Some(item) = self.ext_items.iter().find(|i| i.enabled && is_bridge(&i.path)).cloned() else { return };
        if !crate::bridge::can_go_back(&dir) {
            return;
        }
        self.unload_extension(&item.path);
        if let Err(e) = crate::bridge::go_back(&dir) {
            eprintln!("dim: could not go back to the earlier 1Password: {e}");
        }
        self.parse_extension(&item.path, item.safari, false);
        self.rebuild_ext_menu();
    }

    /// WebKit's tracking prevention clears what sites nobody visits have
    /// stored, and takes extensions for such sites: seconds after launch it
    /// would delete their databases. Exempt their addresses, and only those.
    fn keep_extension_data(&self) {
        let urls: Vec<_> = self.ext_items.iter().filter_map(|i| NSURL::URLWithString(&ns(&format!("webkit-extension://{}", i.host)))).collect();
        let sites = NSSet::from_retained_slice(&urls);
        unsafe {
            let store = data_store(self.mtm);
            if store.respondsToSelector(sel!(_setPersistedSites:)) {
                let _: () = msg_send![&*store, _setPersistedSites: &*sites];
            } else {
                eprintln!("dim: this macOS cannot protect extension data");
            }
        }
    }

    /// Stop a running extension and take its button away.
    fn unload_extension(&mut self, path: &str) {
        // A popup still fading out when its extension goes away crashes
        // WebKit: shut it first, without the animation.
        if let Some(action) = self.ext_popup.take() {
            if let Some(popover) = unsafe { action.popupPopover() } {
                popover.setAnimates(false);
                popover.close();
            }
        }
        let Some(i) = self.ext_paths.iter().position(|p| p == path) else { return };
        let (_, ctx) = self.extensions.remove(i);
        self.ext_paths.remove(i);
        self.each_win(|a| {
            if i < a.w.ext_buttons.len() {
                let (button, _) = a.w.ext_buttons.remove(i);
                button.removeFromSuperview();
            }
            for (n, b) in a.w.ext_buttons.iter().enumerate() {
                b.0.set_arg(n as u32);
            }
            a.layout();
        });
        crate::host::close_all(&ctx);
        if let Err(e) = unsafe { self.ext_controller.unloadExtensionContext_error(&ctx) } {
            eprintln!("dim: extension did not stop: {}", e.localizedDescription());
        }
    }

    fn ext_name(&self, path: &str) -> String {
        let loaded = self.ext_paths.iter().position(|p| p == path).map(|i| self.extensions[i].0.clone());
        let known = || self.ext_items.iter().find(|i| i.path == path).map(|i| i.name.clone()).filter(|n| !n.is_empty());
        loaded.or_else(known).unwrap_or_else(|| std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())
    }

    /// The ways to add an extension: what each is called, and its menu tag.
    fn ext_offers(&self) -> Vec<(String, isize)> {
        let mut offers = Vec::new();
        for (k, path) in self.safari_found.iter().enumerate().filter(|(_, p)| !self.ext_items.iter().any(|i| &i.path == *p)) {
            // ".../1Password for Safari.app/Contents/PlugIns/1Password.appex"
            let app = path.split('/').find(|c| c.ends_with(".app")).map(|c| c.trim_end_matches(".app").to_string()).unwrap_or_else(|| self.ext_name(path));
            offers.push((format!("Add “{app}” (installed for Safari)…"), ((k as isize) << 8) | 4));
        }
        if self.bridge_offer() {
            offers.push(("Add 1Password with Its Mac App…".into(), 5));
        }
        offers.push(("Add Unpacked Extension…".into(), 3));
        offers
    }

    fn toggle_ext_panel(&mut self) {
        let popover = self.w.ext_panel.popover.clone();
        if popover.isShown() {
            return popover.close();
        }
        self.fill_ext_panel();
        self.open_panel(&popover, &self.w.ext_all.0, EXT_W);
    }

    fn refresh_ext_panel(&self) {
        if self.w.ext_panel.popover.isShown() {
            self.fill_ext_panel();
        }
    }

    fn fill_ext_panel(&self) {
        let (mtm, p) = (self.mtm, &self.w.ext_panel);
        for v in p.list.subviews().iter() {
            v.removeFromSuperview();
        }
        let (mut parts, mut said) = (Vec::new(), Vec::new());
        let (head, inner) = (34.0, EXT_W - 12.0);
        let mut y = 0.0;
        let part = |role: Role, arg: u32, frame: NSRect, radius: f64, says: &str| {
            let v = DimView::new(mtm, role, arg);
            set_radius(&v, radius);
            v.setFrame(frame);
            v.setToolTip(Some(&ns(says)));
            v.setAccessibilityLabel(Some(&ns(says)));
            v
        };
        for (i, item) in self.ext_items.iter().enumerate() {
            let name = self.ext_name(&item.path);
            let running = self.ext_paths.iter().position(|p| *p == item.path);
            let row = part(Role::ExtRow, i as u32, rect(6.0, y, inner, EXT_ROW_H), 8.0, if running.is_some() { "Open" } else { &name });
            let size = NSSize::new(18.0, 18.0);
            let own = running.and_then(|r| {
                let ext = unsafe { self.extensions[r].1.webExtension() };
                unsafe { ext.actionIconForSize(size).or_else(|| ext.iconForSize(size)) }
            });
            let icon = symbol(mtm, "puzzlepiece.extension", 13.0, &self.tone(MUTED));
            if own.is_some() {
                icon.setImage(own.as_deref());
                icon.setContentTintColor(None);
                icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            }
            icon.setFrame(rect(8.0, (EXT_ROW_H - 18.0) / 2.0, 18.0, 18.0));
            row.addSubview(&icon);
            let state = if running.is_some() { "On" } else if item.enabled { "Not running" } else { "Off" };
            let title = label(mtm, &name, &font(12.5, false, false), &self.tone(TEXT));
            let detail = label(mtm, state, &font(10.5, true, false), &self.tone(MUTED));
            place(&title, 36.0, 15.0, inner - 36.0 - 78.0);
            place(&detail, 36.0, 30.0, inner - 36.0 - 78.0);
            row.addSubview(&title);
            row.addSubview(&detail);
            // The switch.
            let (track, knob) = self.switch_colors(item.enabled);
            let switch = part(Role::ExtSwitch, i as u32, rect(inner - 70.0, (EXT_ROW_H - 18.0) / 2.0, 32.0, 18.0), 9.0, if item.enabled { "Turn off" } else { "Turn on" });
            set_bg(&switch, &track);
            let dot = NSView::new(mtm);
            set_bg(&dot, &knob);
            set_radius(&dot, 7.0);
            dot.setFrame(rect(if item.enabled { 16.0 } else { 2.0 }, 2.0, 14.0, 14.0));
            switch.addSubview(&dot);
            row.addSubview(&switch);
            let (remove, x) = icon_button(mtm, Role::ExtRemove, "xmark", 9.5, &self.tone(MUTED));
            remove.set_arg(i as u32);
            remove.setToolTip(Some(ns_string!("Remove")));
            remove.setFrame(rect(inner - 30.0, (EXT_ROW_H - 24.0) / 2.0, 24.0, 24.0));
            x.setFrame(rect(0.0, 0.0, 24.0, 24.0));
            row.addSubview(&remove);
            p.list.addSubview(&row);
            parts.extend([row, switch, remove]);
            said.push(format!("{name}: {state}"));
            y += EXT_ROW_H;
        }
        if self.ext_items.is_empty() {
            let none = label(mtm, "You don’t have any extensions yet", &font(12.0, false, false), &self.tone(FAINT));
            none.setAlignment(NSTextAlignment::Center);
            place(&none, 0.0, 22.0, EXT_W);
            p.list.addSubview(&none);
            y += 44.0;
        }
        let rule = NSView::new(mtm);
        set_bg(&rule, &self.wash(0.08));
        rule.setFrame(rect(14.0, y + 5.0, EXT_W - 28.0, 1.0));
        p.list.addSubview(&rule);
        y += 11.0;
        for (title, tag) in self.ext_offers() {
            let row = part(Role::ExtAdd, tag as u32, rect(6.0, y, inner, EXT_ADD_H), 8.0, &title);
            let plus = symbol(mtm, "plus", 10.5, &self.tone(MUTED));
            plus.setFrame(rect(8.0, (EXT_ADD_H - 18.0) / 2.0, 18.0, 18.0));
            let text = label(mtm, &title.replace(" (installed for Safari)", ""), &font(12.0, false, false), &self.tone(MUTED));
            place(&text, 36.0, EXT_ADD_H / 2.0, inner - 44.0);
            row.addSubview(&plus);
            row.addSubview(&text);
            p.list.addSubview(&row);
            parts.push(row);
            said.push(title);
            y += EXT_ADD_H;
        }
        let shown = y.min(self.w.root.bounds().size.height - 120.0).clamp(80.0, 440.0);
        p.title.setTextColor(Some(&self.tone(TEXT)));
        place(&p.title, 14.0, head / 2.0 + 2.0, 160.0);
        p.scroll.setFrame(rect(0.0, head, EXT_W, shown));
        p.list.setFrame(rect(0.0, 0.0, EXT_W, y));
        self.dress_panel(ink_ui::EXTENSIONS, &p.popover, &self.w.ext_all.0, NSSize::new(EXT_W, head + shown + 6.0));
        *p.parts.borrow_mut() = parts;
        *p.said.borrow_mut() = said;
    }

    fn rebuild_ext_menu(&self) {
        let mtm = self.mtm;
        let menu = &self.ext_menu;
        menu.removeAllItems();
        let make = |title: &str, tag: isize, on: bool| {
            let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), Some(sel!(extMenu:)), ns_string!("")) };
            unsafe { it.setTarget(Some(&self.handler)) };
            it.setTag(tag);
            it.setState(if on { 1 } else { 0 });
            it
        };
        let label_of = |path: &str| self.ext_name(path);
        for (i, item) in self.ext_items.iter().enumerate() {
            let holder = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(&label_of(&item.path)), None, ns_string!("")) };
            let sub = NSMenu::new(mtm);
            sub.addItem(&make("Enabled", ((i as isize) << 8) | 1, item.enabled));
            sub.addItem(&make("Remove", ((i as isize) << 8) | 2, false));
            holder.setSubmenu(Some(&sub));
            menu.addItem(&holder);
        }
        if self.ext_items.is_empty() {
            // No action, so macOS shows it greyed out.
            let none = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), ns_string!("You don’t have any extensions yet"), None, ns_string!("")) };
            none.setEnabled(false);
            menu.addItem(&none);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for (title, tag) in self.ext_offers() {
            menu.addItem(&make(&title, tag, false));
        }
        self.refresh_ext_panel();
        self.sync_settings_extensions();
    }

    /// Show the same list in the Settings window's Extensions pane.
    fn sync_settings_extensions(&self) {
        let Some(ui) = &self.settings else { return };
        let added: Vec<settings::ExtRow> = self
            .ext_items
            .iter()
            .map(|item| {
                let running = self.ext_paths.iter().position(|p| *p == item.path);
                let name = self.ext_name(&item.path);
                settings::ExtRow { name, enabled: item.enabled, running: running.is_some() }
            })
            .collect();
        let safari: Vec<(usize, String)> = self
            .safari_found
            .iter()
            .enumerate()
            .filter(|(_, p)| !self.ext_items.iter().any(|i| &i.path == *p))
            .map(|(k, p)| (k, p.split('/').find(|c| c.ends_with(".app")).map(|c| c.trim_end_matches(".app").to_string()).unwrap_or_else(|| p.clone())))
            .collect();
        ui.sync_extensions(&added, &safari, self.bridge_offer());
    }

    fn ext_menu_action(&mut self, tag: isize) {
        let (i, code) = ((tag >> 8) as usize, tag & 0xFF);
        match code {
            1 => {
                let Some(item) = self.ext_items.get_mut(i) else { return };
                item.enabled = !item.enabled;
                let item = item.clone();
                if item.enabled {
                    self.only_one_1password(&item.path);
                }
                self.save_ext_items();
                if item.enabled {
                    self.parse_extension(&item.path, item.safari, false);
                } else {
                    self.unload_extension(&item.path);
                }
                self.rebuild_ext_menu();
            }
            2 => {
                if i < self.ext_items.len() {
                    let item = self.ext_items.remove(i);
                    self.save_ext_items();
                    self.unload_extension(&item.path);
                    self.rebuild_ext_menu();
                }
            }
            3 => {
                let panel = NSOpenPanel::openPanel(self.mtm);
                panel.setCanChooseDirectories(true);
                panel.setCanChooseFiles(false);
                panel.setMessage(Some(ns_string!("Choose the folder that contains the extension’s manifest.json")));
                if panel.runModal() == NSModalResponseOK {
                    if let Some(path) = panel.URL().and_then(|u| u.path()) {
                        self.parse_extension(&path.to_string(), false, true);
                    }
                }
            }
            4 => {
                if let Some(path) = self.safari_found.get(i).cloned() {
                    self.parse_extension(&path, true, true);
                }
            }
            5 => {
                if self.bridge_busy || !self.bridge_offer() {
                    return;
                }
                self.bridge_busy = true;
                self.set_notice("getting 1Password from Mozilla’s add-ons site…");
                let dir = self.data_dir.join("extensions");
                std::thread::spawn(move || {
                    let result = crate::bridge::fetch(&dir, true);
                    dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::BridgeFetched(result)));
                });
            }
            _ => {}
        }
    }

    fn extension_parsed(&mut self, name: String, path: String, result: Result<Retained<WKWebExtension>, String>) {
        if self.ext_paths.contains(&path) {
            return;
        }
        let ext = match result {
            Ok(ext) => ext,
            Err(e) => {
                eprintln!("dim: extension {name} did not load: {e}");
                self.set_notice(&format!("extension {name} failed to load"));
                return;
            }
        };
        self.keep_extension_data();
        unsafe {
            let ctx = WKWebExtensionContext::contextForExtension(&ext);
            // A stable id keeps the extension's storage across launches.
            ctx.setUniqueIdentifier(&ns(&format!("dim-{name}")));
            if let Some(url) = self.ext_items.iter().find(|i| i.path == path).and_then(|i| NSURL::URLWithString(&ns(&format!("webkit-extension://{}", i.host)))) {
                ctx.setBaseURL(&url);
            }
            ctx.setInspectable(true);
            // A throwaway profile counts as private browsing to WebKit.
            ctx.setHasAccessToPrivateData(self.ephemeral);
            // Putting an extension in the folder is the user's consent:
            // grant what its manifest asks for.
            for p in ext.requestedPermissions().iter() {
                ctx.setPermissionStatus_forPermission(WKWebExtensionContextPermissionStatus::GrantedExplicitly, &p);
            }
            for m in ext.allRequestedMatchPatterns().iter() {
                ctx.setPermissionStatus_forMatchPattern(WKWebExtensionContextPermissionStatus::GrantedExplicitly, &m);
            }
            if let Err(e) = self.ext_controller.loadExtensionContext_error(&ctx) {
                eprintln!("dim: extension {name} did not start: {}", e.localizedDescription());
                return;
            }
            for e in ctx.errors().iter() {
                eprintln!("dim: extension {name}: {}", e.localizedDescription());
            }
            if ext.hasBackgroundContent() {
                let label = name.clone();
                let block = RcBlock::new(move |err: *mut NSError| {
                    if let Some(e) = err.as_ref() {
                        eprintln!("dim: extension {label} background: {}", e.localizedDescription());
                    }
                });
                ctx.loadBackgroundContentWithCompletionHandler(&block);
            }
            let shown = ext.displayName().map(|s| s.to_string()).unwrap_or(name);
            self.ext_paths.push(path);
            self.extensions.push((shown, ctx));
        }
        // Its button, in every window's status line.
        let index = self.extensions.len() - 1;
        let (shown, path) = (self.extensions[index].0.clone(), self.ext_paths[index].clone());
        if let Some(item) = self.ext_items.iter_mut().find(|i| i.path == path && i.name != shown) {
            item.name = shown;
            self.save_ext_items();
        }
        self.each_win(|a| {
            a.add_ext_button(index);
            a.layout();
        });
    }

    /// Give the current window a status-line button for extension `i`.
    fn add_ext_button(&mut self, i: usize) {
        let Some((shown, ctx)) = self.extensions.get(i) else { return };
        let size = NSSize::new(16.0, 16.0);
        let ext = unsafe { ctx.webExtension() };
        let icon = unsafe { ext.actionIconForSize(size).or_else(|| ext.iconForSize(size)) }.or_else(|| symbol_image("puzzlepiece.extension", 12.0));
        let button = DimView::new(self.mtm, Role::ExtAction, i as u32);
        set_radius(&button, 6.0);
        let view = NSImageView::new(self.mtm);
        view.setImage(icon.as_deref());
        view.setContentTintColor(Some(&self.tone(MUTED)));
        view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        button.addSubview(&view);
        button.setToolTip(Some(&ns(shown)));
        self.w.status.addSubview(&button);
        self.w.ext_buttons.push((button, view));
    }

    // ---- content blocking -------------------------------------------------

    /// Fetch the compiled rule list, compiling it only when the rules changed.
    fn load_rules(&mut self) {
        let Some(store) = rule_store(self.mtm) else { return };
        let json = blocker::rules(&blocker::extra_hosts(&self.data_dir));
        let id = ns(&blocker::identifier(&json));
        let (store2, id2) = (store.clone(), id.clone());
        let found = RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| {
            if let Some(list) = unsafe { Retained::retain(list) } {
                dispatch(Event::Rules(Some(list)));
                return;
            }
            let compiled = RcBlock::new(|list: *mut WKContentRuleList, err: *mut NSError| {
                if let Some(err) = unsafe { err.as_ref() } {
                    eprintln!("dim: block list did not compile: {}", err.localizedDescription());
                }
                dispatch(Event::Rules(unsafe { Retained::retain(list) }));
            });
            unsafe { store2.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(&id2), Some(&ns(&json)), Some(&compiled)) };
        });
        unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&id), Some(&found)) };
    }

    /// The lists in force: the full filter lists when we have them,
    /// otherwise the built-in hosts.
    fn active_rules(&self) -> Vec<Retained<WKContentRuleList>> {
        if !self.config.block_trackers {
            Vec::new()
        } else if !self.full.is_empty() {
            self.full.clone()
        } else {
            self.rules.iter().cloned().collect()
        }
    }

    /// Load the full lists WebKit compiled earlier; rebuild when they are
    /// missing or old.
    fn load_full_rules(&mut self) {
        if self.test && std::env::var_os("DIM_FILTER_LISTS").is_none() {
            return;
        }
        let ids = blocker::active_ids(&self.data_dir);
        let Some(store) = rule_store(self.mtm) else { return };
        self.full_pending.clear();
        self.full_expected = ids.len();
        for id in &ids {
            let key = id.clone();
            let block = RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| {
                dispatch(Event::FullRule { id: key.clone(), list: unsafe { Retained::retain(list) }, rules: 0, fresh: false });
            });
            unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&ns(id)), Some(&block)) };
        }
        if ids.is_empty() || blocker::stale(&self.data_dir) {
            self.build_full_rules();
        }
    }

    fn build_full_rules(&mut self) {
        if self.full_building {
            return;
        }
        self.full_building = true;
        let dir = self.data_dir.clone();
        std::thread::Builder::new()
            .name("dim-filters".into())
            .spawn(move || {
                let chunks = blocker::build_full(&dir);
                dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::FullBuilt(chunks)));
            })
            .ok();
    }

    fn full_built(&mut self, chunks: Option<Vec<blocker::Chunk>>) {
        self.full_building = false;
        let Some(chunks) = chunks else { return };
        let ids: Vec<String> = chunks.iter().map(|c| c.id.clone()).collect();
        if !self.full.is_empty() && ids == blocker::active_ids(&self.data_dir) {
            return; // nothing changed upstream
        }
        let Some(store) = rule_store(self.mtm) else { return };
        self.full_pending.clear();
        self.full_expected = chunks.len();
        for chunk in chunks {
            let (key, rules) = (chunk.id.clone(), chunk.rules);
            let block = RcBlock::new(move |list: *mut WKContentRuleList, err: *mut NSError| {
                if let Some(err) = unsafe { err.as_ref() } {
                    eprintln!("dim: filter list did not compile: {}", err.localizedDescription());
                }
                dispatch(Event::FullRule { id: key.clone(), list: unsafe { Retained::retain(list) }, rules, fresh: true });
            });
            unsafe { store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(&ns(&chunk.id)), Some(&ns(&chunk.json)), Some(&block)) };
        }
    }

    fn full_rule(&mut self, id: String, list: Option<Retained<WKContentRuleList>>, rules: usize, fresh: bool) {
        self.full_pending.push((id, list, rules));
        if self.full_pending.len() < self.full_expected {
            return;
        }
        let pending = std::mem::take(&mut self.full_pending);
        self.full_expected = 0;
        if pending.iter().any(|p| p.1.is_none()) {
            // A stored list is gone, or one failed to compile: rebuild once
            // if this was only a lookup, otherwise keep what we have.
            if !fresh {
                self.build_full_rules();
            }
            return;
        }
        let old = blocker::active_ids(&self.data_dir);
        let ids: Vec<String> = pending.iter().map(|p| p.0.clone()).collect();
        let total: usize = pending.iter().map(|p| p.2).sum();
        self.full = pending.into_iter().filter_map(|p| p.1).collect();
        self.apply_rules();
        if fresh {
            blocker::set_active_ids(&self.data_dir, &ids);
            if let Some(store) = rule_store(self.mtm) {
                for stale in old.iter().filter(|o| !ids.contains(o)) {
                    // WebKit calls the handler without checking for one.
                    let done = RcBlock::new(|_: *mut NSError| {});
                    unsafe { store.removeContentRuleListForIdentifier_completionHandler(Some(&ns(stale)), Some(&done)) };
                }
            }
            self.set_notice(&format!("filter lists ready: {total} rules"));
        }
    }

    /// Put the rule list on (or take it off) every open tab.
    fn apply_rules(&mut self) {
        self.each_win(|a| a.apply_rules_here());
    }

    fn apply_rules_here(&mut self) {
        for tab in &self.w.tabs {
            let controller = unsafe { tab.web.configuration().userContentController() };
            unsafe {
                controller.removeAllContentRuleLists();
                for list in self.active_rules() {
                    controller.addContentRuleList(&list);
                }
            }
        }
    }

    // ---- settings ------------------------------------------------------

    /// Apply one change from the Settings window straight away.
    fn setting_changed(&mut self, tag: isize) {
        let Some(ui) = &self.settings else { return };
        match tag {
            settings::TABS => self.config.vertical_tabs = ui.tabs_vertical(),
            settings::SIDEBAR => self.config.sidebar_visible = ui.sidebar_open(),
            settings::MOTION => self.config.motion = ui.motion_on(),
            settings::SEARCH | settings::CUSTOM => {
                if let Some(url) = ui.search_url() {
                    self.config.search_url = url;
                    omnibox::set_search_url(&self.config.search_url);
                } else {
                    // "Custom…" chosen but nothing typed yet: show the field.
                    ui.show_custom(true);
                    ui.window.makeFirstResponder(Some(&ui.custom));
                    return;
                }
            }
            settings::BLOCK => {
                self.config.block_trackers = ui.block_on();
                self.apply_rules();
            }
            settings::UPDATES => {
                self.config.check_for_updates = ui.updates_on();
                if let Some(updater) = &self.updater {
                    updater.set_automatic(self.config.check_for_updates);
                }
            }
            t if (settings::PANE..settings::PANE + settings::PANES.len() as isize).contains(&t) => return ui.show_pane((t - settings::PANE) as usize),
            settings::DEFAULT_BROWSER => return self.handle(Event::MakeDefault),
            settings::CHECK_NOW => return self.run(Command::CheckForUpdates),
            settings::SHOW_HISTORY => return self.run(Command::ShowHistory),
            settings::CLEAR_DATA => return self.run(Command::ClearAllSiteData),
            settings::CLEAR_HISTORY => {
                if self.confirm("Clear all browsing history?", "This cannot be undone.", "Clear History") {
                    self.run(Command::ClearHistory);
                }
                return;
            }
            settings::OPEN_FOLDER => {
                NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&ns(&self.data_dir.to_string_lossy())));
                return;
            }
            // Extensions pane: the same actions as the Extensions menu.
            t if t >= settings::EXT_BRIDGE => return self.ext_menu_action(5),
            t if t >= settings::EXT_ADD_FOLDER => return self.ext_menu_action(3),
            t if t >= settings::EXT_ADD_SAFARI => return self.ext_menu_action(((t - settings::EXT_ADD_SAFARI) << 8) | 4),
            t if t >= settings::EXT_REMOVE => return self.ext_menu_action(((t - settings::EXT_REMOVE) << 8) | 2),
            t if t >= settings::EXT_TOGGLE => return self.ext_menu_action(((t - settings::EXT_TOGGLE) << 8) | 1),
            t if t >= settings::FORGET => {
                // Forget one site permission; the site will ask again.
                let row = ui.rows.borrow().get((t - settings::FORGET) as usize).cloned();
                if let Some((origin, what)) = row {
                    perms::forget(&origin, &what);
                    ui.sync_permissions();
                }
                return;
            }
            settings::OPEN_FILE => {
                self.config.save(&self.data_dir);
                let path = Config::path(&self.data_dir);
                NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy())));
                return;
            }
            _ => return,
        }
        self.config.save(&self.data_dir);
        // Settings are shared, so every window follows.
        self.each_win(|a| {
            a.w.peeking = false;
            a.animated(|b| b.layout());
        });
    }

    // ---- history and site data ----------------------------------------

    /// Show the history page in tab `i`.
    fn show_history(&mut self, i: usize) {
        let html = pages::history(self.history.entries());
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.internal = Some("history");
        tab.pending = None;
        tab.failed = None;
        tab.url = "dim://history".to_string();
        tab.title = "History".to_string();
        unsafe { tab.web.loadHTMLString_baseURL(&ns(&html), None) };
        self.refresh();
    }

    /// Ask before something that cannot be undone. Tests say yes.
    fn confirm(&self, title: &str, detail: &str, button: &str) -> bool {
        if self.test {
            return true;
        }
        let alert = NSAlert::new(self.mtm);
        alert.setMessageText(&ns(title));
        alert.setInformativeText(&ns(detail));
        alert.addButtonWithTitle(&ns(button));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        alert.runModal() == NSAlertFirstButtonReturn
    }

    /// Remove cookies, storage and caches: for the current site, or all.
    fn clear_site_data(&mut self, all: bool) {
        let Some(tab) = self.w.tabs.get(self.w.active) else { return };
        let store = unsafe { tab.web.configuration().websiteDataStore() };
        let types = unsafe { WKWebsiteDataStore::allWebsiteDataTypes(self.mtm) };
        if all {
            if !self.confirm("Clear all website data?", "You will be signed out of sites, and what they stored on this Mac will be removed.", "Clear Data") {
                return;
            }
            let done = RcBlock::new(|| dispatch(Event::DataCleared("website data cleared".into(), false)));
            unsafe { store.removeDataOfTypes_modifiedSince_completionHandler(&types, &NSDate::distantPast(), &done) };
            return;
        }
        // "www.example.co" and "example.co" store under the same name.
        let host = host_of(&tab.url);
        let site = host.rsplitn(3, '.').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(".");
        if site.is_empty() {
            return;
        }
        let (store2, types2, label) = (store.clone(), types.clone(), site.clone());
        let found = RcBlock::new(move |records: std::ptr::NonNull<NSArray<WKWebsiteDataRecord>>| {
            let mine: Vec<Retained<WKWebsiteDataRecord>> = unsafe { records.as_ref() }.iter().filter(|r| unsafe { r.displayName() }.to_string().ends_with(&label)).collect();
            let label = label.clone();
            let done = RcBlock::new(move || dispatch(Event::DataCleared(format!("cleared data for {label}"), true)));
            unsafe { store2.removeDataOfTypes_forDataRecords_completionHandler(&types2, &NSArray::from_retained_slice(&mine), &done) };
        });
        unsafe { store.fetchDataRecordsOfTypes_completionHandler(&types, &found) };
    }

    // ---- downloads -----------------------------------------------------

    fn save_downloads(&self) {
        let file = DownloadsFile { done: self.downloads.clone(), stopped: self.stopped.clone() };
        if let Ok(bytes) = serde_json::to_vec_pretty(&file) {
            let _ = std::fs::write(self.data_dir.join("downloads.json"), bytes);
        }
    }

    /// Remember a cancelled or failed download so it can be restarted.
    fn stop_entry(&mut self, name: String, url: String, path: String, resume: Option<Vec<u8>>, failed: bool) {
        // Without resume data the partial file is no use to anyone.
        if resume.is_none() {
            let _ = std::fs::remove_file(&path);
        }
        if !url.is_empty() {
            self.forget_stopped(&url);
            let resume = resume.map(|bytes| NSData::with_bytes(&bytes).base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0)).to_string());
            self.stopped.insert(0, StoppedDownload { name, url, failed, path, resume });
            while self.stopped.len() > 20 {
                if let Some(old) = self.stopped.pop() {
                    let _ = std::fs::remove_file(&old.path);
                }
            }
        }
        self.save_downloads();
        self.layout();
        self.refresh_downloads();
    }

    /// Drop a stopped entry (and its partial file) for this address.
    fn forget_stopped(&mut self, url: &str) {
        for old in self.stopped.iter().filter(|s| s.url == url) {
            let _ = std::fs::remove_file(&old.path);
        }
        self.stopped.retain(|s| s.url != url);
    }

    fn cancel_download(&mut self, key: usize) {
        if let Some(d) = self.downloading.remove(&key) {
            self.set_notice(&format!("paused {}", d.name));
            // WebKit hands back what it needs to continue later, if the
            // server supports that.
            let (name, url, path) = (d.name.clone(), d.url.clone(), d.path.clone());
            let block = RcBlock::new(move |resume: *mut NSData| {
                let data = unsafe { resume.as_ref() }.map(|d| d.to_vec());
                dispatch(Event::Download(0, Download::Stopped(name.clone(), url.clone(), path.clone(), data)));
            });
            unsafe { d.download.cancel(Some(&block)) };
            self.layout();
            self.refresh_downloads();
        }
    }

    /// Continue a stopped download from where it stopped when possible,
    /// otherwise start it again from its address.
    fn restart_download(&mut self, i: usize) {
        let (Some(entry), Some(tab)) = (self.stopped.get(i).cloned(), self.w.tabs.get(self.w.active)) else { return };
        let handler = self.handler.clone();
        let data = entry.resume.as_ref().filter(|_| entry.resumable()).and_then(|b64| NSData::initWithBase64EncodedString_options(NSData::alloc(), &ns(b64), NSDataBase64DecodingOptions(0)));
        if let Some(data) = data {
            // A resumed download keeps its file, so WebKit does not ask
            // where to save it: announce it ourselves.
            let (name, path) = (entry.name.clone(), entry.path.clone());
            let block = RcBlock::new(move |download: std::ptr::NonNull<WKDownload>| {
                let download = unsafe { download.as_ref() };
                unsafe { download.setDelegate(Some(ProtocolObject::from_ref(&*handler))) };
                if let Some(keep) = unsafe { Retained::retain(download as *const WKDownload as *mut WKDownload) } {
                    dispatch(Event::Download(download as *const WKDownload as usize, Download::Started(name.clone(), path.clone(), keep)));
                }
            });
            // The entry leaves the list now; its file is still needed.
            self.stopped.retain(|s| s.url != entry.url);
            unsafe { tab.web.resumeDownloadFromResumeData_completionHandler(&data, &block) };
            return;
        }
        let Some(url) = NSURL::URLWithString(&ns(&entry.url)) else { return };
        let block = RcBlock::new(move |download: std::ptr::NonNull<WKDownload>| {
            unsafe { download.as_ref().setDelegate(Some(ProtocolObject::from_ref(&*handler))) };
        });
        unsafe { tab.web.startDownloadUsingRequest_completionHandler(&NSURLRequest::requestWithURL(&url), &block) };
    }

    fn toggle_downloads(&mut self) {
        if self.w.dl.popover.isShown() {
            self.w.dl.popover.close();
            return;
        }
        self.refresh_downloads();
        self.open_panel(&self.w.dl.popover, &self.w.dl.button, DL_W);
        self.refresh_downloads();
    }

    /// Fill the downloads panel: running first, then stopped, then finished.
    fn refresh_downloads(&mut self) {
        let active = !self.downloading.is_empty();
        self.w.dl.button_icon.setContentTintColor(Some(&*if active && self.w.ink.tone.is_none() { rgb(ACCENT, 1.0) } else { self.tone(if active { TEXT } else { MUTED }) }));
        let mut keys: Vec<usize> = self.downloading.keys().copied().collect();
        keys.sort_by_key(|k| std::cmp::Reverse(self.downloading[k].started));
        let mut shown: Vec<DownloadRow> = keys.into_iter().map(DownloadRow::Active).collect();
        shown.extend((0..self.stopped.len()).map(DownloadRow::Stopped));
        shown.extend((0..self.downloads.len()).map(DownloadRow::Done));
        let n = shown.len();
        while self.w.dl.rows.len() < n {
            let row = download_row(self.mtm, self.w.dl.rows.len(), &self.w.dl.list);
            self.w.dl.rows.push(row);
        }
        let head = 34.0;
        let visible = n.min(DL_ROWS) as f64 * DL_ROW_H;
        let h = head + if n == 0 { 56.0 } else { visible + 6.0 };
        self.w.dl.scroll.setHidden(n == 0);
        self.w.dl.scroll.setFrame(rect(0.0, head, DL_W, visible));
        self.w.dl.list.setFrame(rect(0.0, 0.0, DL_W, n as f64 * DL_ROW_H));
        // The popover places and sizes the panel itself.
        self.dress_panel(ink_ui::DOWNLOADS, &self.w.dl.popover, &self.w.dl.button, NSSize::new(DL_W, h));
        self.w.dl.title.setTextColor(Some(&self.tone(TEXT)));
        self.w.dl.clear_text.setTextColor(Some(&self.tone(MUTED)));
        self.w.dl.empty.setTextColor(Some(&self.tone(FAINT)));
        place(&self.w.dl.title, 14.0, head / 2.0 + 2.0, 160.0);
        let can_clear = !self.stopped.is_empty() || !self.downloads.is_empty();
        self.w.dl.clear.setHidden(!can_clear);
        self.w.dl.clear.setFrame(rect(DL_W - 58.0, 8.0, 46.0, 20.0));
        place(&self.w.dl.clear_text, 0.0, 10.0, 46.0);
        self.w.dl.empty.setHidden(n > 0);
        set_text(&self.w.dl.empty, "You haven’t downloaded anything yet");
        place(&self.w.dl.empty, 0.0, head + 24.0, DL_W);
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
                    let e = &self.stopped[s];
                    if e.resumable() {
                        let kept = std::fs::metadata(&e.path).map(|m| m.len()).unwrap_or(0);
                        (e.name.clone(), format!("Paused at {}", bytes_text(kept as f64)), None, "play.fill", "Resume")
                    } else {
                        (e.name.clone(), if e.failed { "Failed".to_string() } else { "Cancelled".to_string() }, None, "arrow.clockwise", "Download again")
                    }
                }
                DownloadRow::Done(d) => {
                    let (name, path) = &self.downloads[d];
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

    fn download_action(&mut self, row: usize) {
        match self.w.dl.shown.get(row).copied() {
            Some(DownloadRow::Active(key)) => self.cancel_download(key),
            Some(DownloadRow::Stopped(i)) => self.restart_download(i),
            Some(DownloadRow::Done(i)) => {
                if let Some((_, path)) = self.downloads.get(i) {
                    NSWorkspace::sharedWorkspace().selectFile_inFileViewerRootedAtPath(Some(&ns(path)), ns_string!(""));
                }
            }
            None => {}
        }
    }

    // ---- favicons -------------------------------------------------------

    fn want_icon(&mut self, id: u32, url: String) {
        let Some(i) = self.index_of(id) else { return };
        self.w.tabs[i].icon_url = url.clone();
        if url.is_empty() || self.icons.contains_key(&url) {
            self.paint_tabs();
            return;
        }
        let Some(nsurl) = NSURL::URLWithString(&ns(&url)) else { return };
        let key = url;
        let block = RcBlock::new(move |data: *mut NSData, _resp: *mut NSURLResponse, _err: *mut NSError| {
            let bytes = unsafe { data.as_ref() }.map(|d| d.to_vec()).unwrap_or_default();
            let key = key.clone();
            dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::Icon(key, bytes)));
        });
        let task = unsafe { NSURLSession::sharedSession().dataTaskWithURL_completionHandler(&nsurl, &block) };
        task.resume();
    }

    fn got_icon(&mut self, url: String, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let data = NSData::with_bytes(&bytes);
        if let Some(img) = NSImage::initWithData(NSImage::alloc(), &data) {
            // Keep a copy on disk for tabs restored asleep.
            let path = self.icon_file(&url);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, &bytes);
            self.icons.insert(url, img);
            self.each_win(|a| a.paint_tabs());
        }
    }

    /// Where an icon is cached: `<data>/icons/<hash of its address>`.
    fn icon_file(&self, url: &str) -> std::path::PathBuf {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in url.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
        self.data_dir.join("icons").join(format!("{h:016x}"))
    }

    fn load_saved_icon(&mut self, url: &str) {
        if self.icons.contains_key(url) {
            return;
        }
        let Ok(bytes) = std::fs::read(self.icon_file(url)) else { return };
        if let Some(img) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&bytes)) {
            self.icons.insert(url.to_string(), img);
        }
    }

    /// Drop cached icons no open tab uses that are older than 60 days.
    fn prune_icons(&self) {
        let keep: std::collections::HashSet<std::path::PathBuf> = self.w.tabs.iter().filter(|t| !t.icon_url.is_empty()).map(|t| self.icon_file(&t.icon_url)).collect();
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

    // ---- commands -------------------------------------------------------

    fn run(&mut self, cmd: Command) {
        let web = self.w.tabs.get(self.w.active).map(|t| t.web.clone());
        let n = self.w.tabs.len();
        match cmd {
            Command::Palette(mode) => self.open_palette(mode),
            Command::CloseTab => self.close_tab(self.w.active),
            Command::ReopenClosedTab => {
                if let Some(url) = self.w.closed.pop() {
                    self.add_tab(Some(&url), None, false);
                    self.layout();
                }
            }
            Command::DuplicateTab => {
                if let Some(url) = self.w.tabs.get(self.w.active).map(|t| t.url.clone()) {
                    self.add_tab(Some(&url), None, false);
                    self.layout();
                }
            }
            // Tab commands act on the tabs of the current space.
            Command::NextTab | Command::PrevTab | Command::SelectTab(_) | Command::SelectLastTab | Command::MoveTabLeft | Command::MoveTabRight if n > 0 => {
                let here = self.visible();
                let pos = here.iter().position(|&t| t == self.w.active).unwrap_or(0);
                let m = here.len().max(1);
                match cmd {
                    Command::NextTab => self.activate(here[(pos + 1) % m]),
                    Command::PrevTab => self.activate(here[(pos + m - 1) % m]),
                    Command::SelectTab(i) => {
                        if let Some(&t) = here.get(i) {
                            self.activate(t);
                        }
                    }
                    Command::SelectLastTab => self.activate(here[m - 1]),
                    Command::MoveTabLeft if pos > 0 => {
                        self.w.tabs.swap(here[pos], here[pos - 1]);
                        self.w.active = here[pos - 1];
                        self.layout();
                    }
                    Command::MoveTabRight if pos + 1 < m => {
                        self.w.tabs.swap(here[pos], here[pos + 1]);
                        self.w.active = here[pos + 1];
                        self.layout();
                    }
                    _ => {}
                }
            }
            Command::CloseOtherTabs => {
                let keep = self.w.tabs.get(self.w.active).map(|t| t.id);
                let space = self.w.space;
                while let Some(i) = self.w.tabs.iter().position(|t| t.space == space && t.folder.is_none() && Some(t.id) != keep) {
                    self.close_tab(i);
                }
            }
            Command::CloseTabsToRight => {
                let space = self.w.space;
                while let Some(i) = self.w.tabs.iter().rposition(|t| t.space == space && t.folder.is_none()).filter(|&i| i > self.w.active) {
                    self.close_tab(i);
                }
            }
            Command::Reload | Command::HardReload => {
                let failed = self.w.tabs.get(self.w.active).and_then(|t| t.failed.clone());
                // While a page is still on its way, WebKit's reload would
                // reload the page being left (for a tab just woken, a blank
                // placeholder). Ask again for where the tab is going.
                let uncommitted = self.w.tabs.get(self.w.active).filter(|t| t.loading && !t.url.is_empty() && t.url != "about:blank").map(|t| t.url.clone());
                if let Some(url) = failed.or(uncommitted) {
                    self.load(self.w.active, &url);
                } else if let Some(web) = web {
                    unsafe {
                        if cmd == Command::HardReload { web.reloadFromOrigin() } else { web.reload() };
                    }
                }
            }
            Command::Stop => {
                if let Some(web) = web {
                    unsafe { web.stopLoading() };
                }
            }
            Command::Back => {
                if let Some(web) = web {
                    unsafe { web.goBack() };
                }
            }
            Command::Forward => {
                if let Some(web) = web {
                    unsafe { web.goForward() };
                }
            }
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
                if let Some(tab) = self.w.tabs.get_mut(self.w.active) {
                    tab.zoom = match cmd {
                        Command::ZoomIn => (tab.zoom + 0.1).min(3.0),
                        Command::ZoomOut => (tab.zoom - 0.1).max(0.3),
                        _ => 1.0,
                    };
                    unsafe { tab.web.setPageZoom(tab.zoom) };
                    self.refresh_status();
                }
            }
            Command::DevTools => {
                // WebKit's Web Inspector. `_inspector` is not public API.
                if let Some(web) = web {
                    unsafe {
                        if web.respondsToSelector(sel!(_inspector)) {
                            let inspector: *mut AnyObject = msg_send![&*web, _inspector];
                            if let Some(inspector) = inspector.as_ref() {
                                let visible: bool = msg_send![inspector, isVisible];
                                if visible {
                                    let _: () = msg_send![inspector, close];
                                } else {
                                    let _: () = msg_send![inspector, show];
                                }
                            }
                        }
                    }
                }
            }
            Command::ClearHistory => {
                self.history.clear();
                self.set_notice("history cleared");
            }
            Command::CopyUrl | Command::CopyMarkdownLink => {
                if let Some(tab) = self.w.tabs.get(self.w.active) {
                    let text = if cmd == Command::CopyUrl { tab.url.clone() } else { format!("[{}]({})", tab.title, tab.url) };
                    let pb = NSPasteboard::generalPasteboard();
                    pb.clearContents();
                    pb.setString_forType(&ns(&text), unsafe { NSPasteboardTypeString });
                    self.set_notice("copied");
                }
            }
            Command::ToggleVerticalTabs => {
                self.config.vertical_tabs = !self.config.vertical_tabs;
                self.config.sidebar_visible = true;
                self.config.save(&self.data_dir);
                self.each_win(|a| a.animated(|b| b.layout()));
            }
            Command::ToggleSidebar => {
                self.w.peeking = false;
                if self.config.vertical_tabs {
                    self.config.sidebar_visible = !self.config.sidebar_visible;
                } else {
                    self.config.vertical_tabs = true;
                    self.config.sidebar_visible = true;
                }
                self.config.save(&self.data_dir);
                self.each_win(|a| a.animated(|b| b.layout()));
            }
            Command::ShowDownloads => {
                let dir = download_target("x");
                if let Some(dir) = dir.parent() {
                    NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&ns(&dir.to_string_lossy())));
                }
            }
            Command::OpenSettings => {
                if self.settings.is_none() {
                    self.settings = Some(SettingsUi::new(self.mtm, &self.handler));
                }
                if let Some(ui) = &self.settings {
                    ui.sync(&self.config);
                    ui.sync_permissions();
                    ui.sync_default();
                    ui.window.makeKeyAndOrderFront(None);
                }
                self.sync_settings_extensions();
            }
            Command::Print => {
                if let Some(web) = web {
                    unsafe {
                        let op = web.printOperationWithPrintInfo(&NSPrintInfo::sharedPrintInfo());
                        if let Some(view) = op.view() {
                            view.setFrame(web.bounds());
                        }
                        op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&self.w.window, None, None, std::ptr::null_mut());
                    }
                }
            }
            Command::CheckForUpdates => match &self.updater {
                Some(updater) => updater.check(),
                None => self.set_notice("updates are available in the installed app"),
            },
            Command::Quit => {
                // Save here: the terminate callback cannot reach this state
                // while we are still inside a handler.
                self.each_win(|a| a.save_session());
                self.history.save();
                NSApplication::sharedApplication(self.mtm).terminate(None);
            }
            Command::NextTab | Command::PrevTab | Command::SelectTab(_) | Command::SelectLastTab | Command::MoveTabLeft | Command::MoveTabRight => {}
            Command::NewWindow => self.open_window(None, false),
            Command::NewPrivateWindow => self.open_window(None, true),
            Command::NewSpace => self.new_space(""),
            Command::InkTheme => self.open_ink(),
            Command::NextSpace => self.space_menu_action(0xFF00 | 3),
            Command::PrevSpace => self.space_menu_action(0xFF00 | 4),
            Command::NewFolder => self.space_menu_action(0xFF00 | 23),
            Command::ShowWelcome => {
                let i = self.insert_tab(None);
                self.activate(i);
                self.show_welcome(i, false);
                self.layout();
            }
            Command::ShowHistory => {
                let i = self.insert_tab(None);
                self.activate(i);
                self.show_history(i);
                self.layout();
            }
            Command::SleepOtherTabs => {
                let (space, active) = (self.w.space, self.w.active);
                let mut slept = 0;
                for i in 0..self.w.tabs.len() {
                    let t = &self.w.tabs[i];
                    if i != active && t.space == space && t.pending.is_none() && !t.url.is_empty() && t.internal.is_none() {
                        self.unload(i);
                        slept += 1;
                    }
                }
                self.layout();
                self.set_notice(&format!("{slept} tab{} asleep", if slept == 1 { "" } else { "s" }));
            }
            Command::ViewSource => {
                if let Some(tab) = self.w.tabs.get(self.w.active) {
                    let url = tab.url.clone();
                    let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                        if let Some(html) = unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSString>()) {
                            dispatch(Event::Source(url.clone(), html.to_string()));
                        }
                    });
                    let js = "(document.doctype ? new XMLSerializer().serializeToString(document.doctype) + '\\n' : '') + document.documentElement.outerHTML";
                    unsafe { tab.web.evaluateJavaScript_completionHandler(&ns(js), Some(&block)) };
                }
            }
            Command::ClearSiteData => self.clear_site_data(false),
            Command::ClearAllSiteData => self.clear_site_data(true),
        }
    }

    fn set_notice(&mut self, text: &str) {
        self.w.notice = text.to_string();
        self.notice_counter += 1;
        self.w.notice_seq = self.notice_counter;
        let seq = self.w.notice_seq;
        self.refresh_status();
        let when = dispatch2::DispatchTime::NOW.time(3_000_000_000);
        let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch(Event::ClearNotice(seq)));
    }

    // ---- palette --------------------------------------------------------

    fn open_palette(&mut self, mode: PaletteMode) {
        self.w.palette.mode = mode;
        self.w.palette.open = true;
        self.w.palette.found = None;
        let text = match mode {
            PaletteMode::Navigate => self.w.tabs.get(self.w.active).map(|t| t.url.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        set_text(&self.w.palette.input, &text);
        let placeholder = match mode {
            PaletteMode::All => "Search tabs, commands, history — or type a URL",
            PaletteMode::Navigate => "Go to address or search",
            PaletteMode::NewTab => "Open in new tab",
            PaletteMode::Find => "Find in page",
        };
        let color = self.tone(MUTED);
        let face = font(16.0, false, false);
        let attrs: Retained<NSDictionary<NSAttributedStringKey, AnyObject>> = NSDictionary::from_slices(&[unsafe { NSForegroundColorAttributeName }, unsafe { NSFontAttributeName }], &[&*color as &AnyObject, &*face as &AnyObject]);
        let text = unsafe { NSAttributedString::new_with_attributes(&ns(placeholder), &attrs) };
        self.w.palette.input.setPlaceholderAttributedString(Some(&text));
        self.w.palette.scrim.setHidden(false);
        self.w.window.makeFirstResponder(Some(&self.w.palette.input));
        if let Some(editor) = self.w.palette.input.currentEditor() {
            unsafe { editor.selectAll(None) };
        }
        self.palette_changed();
    }

    fn close_palette(&mut self) {
        if !self.w.palette.open {
            return;
        }
        self.w.palette.open = false;
        self.w.palette.scrim.setHidden(true);
        if let Some(tab) = self.w.tabs.get(self.w.active) {
            self.w.window.makeFirstResponder(Some(&tab.web));
        }
    }

    fn palette_text(&self) -> String {
        self.w.palette.input.stringValue().to_string()
    }

    fn palette_changed(&mut self) {
        if !self.w.palette.open {
            return;
        }
        let text = self.palette_text();
        if self.w.palette.mode == PaletteMode::Find {
            self.w.palette.items.clear();
            self.find(&text, true, true);
        } else {
            // Tabs from every window, this one's first.
            let infos: Vec<TabInfo> = std::iter::once(&self.w).chain(self.others.iter()).flat_map(|w| w.tabs.iter()).map(|t| TabInfo { id: t.id, title: &t.title, url: &t.url }).collect();
            let active: Vec<(String, usize)> = self.downloading.iter().map(|(k, d)| (format!("{} ({})", d.name, d.progress()), *k)).collect();
            let src = Sources { tabs: &infos, history: self.history.entries(), bookmarks: &[], downloads: &self.downloads, active_downloads: &active };
            self.w.palette.items = palette::build(self.w.palette.mode, &text, &src, ROWS, now());
        }
        self.w.palette.selected = 0;
        self.w.palette.pointer = NSEvent::mouseLocation();
        self.layout_palette();
    }

    /// Show "2 of 5" (or "no matches") beside the find field.
    fn show_find_count(&self) {
        let p = &self.w.palette;
        let text = if p.mode != PaletteMode::Find || self.palette_text().is_empty() {
            String::new()
        } else if p.find_total == 0 {
            "no matches".to_string()
        } else {
            format!("{} of {}", p.find_index, p.find_total)
        };
        set_text(&p.count, &text);
    }

    /// `fresh` is a new search term (count it); otherwise step to the
    /// next or previous match.
    fn find(&mut self, text: &str, forward: bool, fresh: bool) {
        let Some(tab) = self.w.tabs.get(self.w.active) else { return };
        if text.is_empty() {
            self.w.palette.find_total = 0;
            self.show_find_count();
            return;
        }
        if fresh {
            // WebKit's find does not report a count, so count the visible
            // text ourselves.
            self.w.palette.find_index = 0;
            let js = format!(
                "(()=>{{const t={}.toLowerCase();const s=(document.body?document.body.innerText:'').toLowerCase();let n=0,i=0;while(t&&(i=s.indexOf(t,i))>=0){{n++;i+=t.length}}return n}})()",
                json(text)
            );
            let term = text.to_string();
            let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                let n = unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSNumber>()).map(|n| n.as_usize()).unwrap_or(0);
                dispatch(Event::FindCount(term.clone(), n));
            });
            unsafe { tab.web.evaluateJavaScript_completionHandler(&ns(&js), Some(&block)) };
        } else if self.w.palette.find_total > 0 {
            let n = self.w.palette.find_total;
            self.w.palette.find_index = if forward { self.w.palette.find_index % n + 1 } else { (self.w.palette.find_index + n - 2) % n + 1 };
            self.show_find_count();
        }
        let config = unsafe { WKFindConfiguration::new(self.mtm) };
        unsafe {
            config.setBackwards(!forward);
            config.setWraps(true);
            config.setCaseSensitive(false);
        }
        let block = RcBlock::new(move |_result: std::ptr::NonNull<WKFindResult>| {});
        unsafe { tab.web.findString_withConfiguration_completionHandler(&ns(text), Some(&config), &block) };
    }

    fn palette_key(&mut self, key: Key) {
        if !self.w.palette.open {
            return;
        }
        let n = self.w.palette.items.len();
        match key {
            Key::Escape => self.close_palette(),
            Key::Up if n > 0 => {
                self.w.palette.selected = (self.w.palette.selected + n - 1) % n;
                self.paint_rows();
            }
            Key::Down if n > 0 => {
                self.w.palette.selected = (self.w.palette.selected + 1) % n;
                self.paint_rows();
            }
            Key::Up | Key::Down => {}
            Key::Enter(shift) => {
                if self.w.palette.mode == PaletteMode::Find {
                    let text = self.palette_text();
                    self.find(&text, !shift, false);
                    return;
                }
                let Some(item) = self.w.palette.items.get(self.w.palette.selected).cloned() else { return };
                let mode = self.w.palette.mode;
                self.close_palette();
                match item.action {
                    palette::Action::Command(cmd) => self.run(cmd),
                    palette::Action::SwitchTab(id) => {
                        // It may be in another window: go there.
                        if self.locate(|t| t.id == id) {
                            if let Some(i) = self.index_of(id) {
                                self.activate(i);
                            }
                            self.w.window.makeKeyAndOrderFront(None);
                            self.key = self.w.id;
                        }
                    }
                    palette::Action::Open(url) => {
                        if mode == PaletteMode::NewTab || self.w.tabs.is_empty() {
                            self.add_tab(Some(&url), None, false);
                            self.layout();
                        } else {
                            self.load(self.w.active, &url);
                            self.refresh();
                        }
                    }
                    palette::Action::CancelDownload(key) => self.cancel_download(key),
                    palette::Action::Reveal(path) => {
                        NSWorkspace::sharedWorkspace().selectFile_inFileViewerRootedAtPath(Some(&ns(&path)), ns_string!(""));
                    }
                }
            }
        }
    }

    // ---- layout and painting -------------------------------------------

    /// Outline the floating sidebar: straight down its right edge, with the
    /// page's corners cut out of a little extra width at both ends.
    fn shape_peek(&self, w: f64, h: f64, top: f64) {
        use objc2_core_graphics::CGMutablePath;
        use objc2_quartz_core::CATransaction;
        let r = PAGE_RADIUS;
        // How far a curve's handles reach to draw a quarter circle.
        let k = r * 0.5523;
        // The edge from the page's top line round to its bottom one, `o` in.
        let edge = |path: &CGMutablePath, o: f64| unsafe {
            CGMutablePath::add_curve_to_point(Some(path), std::ptr::null(), w + r - k, top + o, w + o, top + r - k, w + o, top + r);
            CGMutablePath::add_line_to_point(Some(path), std::ptr::null(), w + o, h - r);
            CGMutablePath::add_curve_to_point(Some(path), std::ptr::null(), w + o, h - r + k, w + r - k, h - o, w + r, h - o);
        };
        let shape = CGMutablePath::new();
        let line = CGMutablePath::new();
        unsafe {
            CGMutablePath::move_to_point(Some(&shape), std::ptr::null(), 0.0, 0.0);
            CGMutablePath::add_line_to_point(Some(&shape), std::ptr::null(), w + r, 0.0);
            CGMutablePath::add_line_to_point(Some(&shape), std::ptr::null(), w + r, top);
            edge(&shape, 0.0);
            CGMutablePath::add_line_to_point(Some(&shape), std::ptr::null(), 0.0, h);
            CGMutablePath::close_subpath(Some(&shape));
            CGMutablePath::move_to_point(Some(&line), std::ptr::null(), w + r, top + 0.5);
        }
        edge(&line, 0.5);
        self.w.peek_shape.setFrame(rect(0.0, 0.0, w + r, h));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.w.peek_mask.setPath(Some(&shape));
        self.w.peek_line.setPath(Some(&line));
        CATransaction::commit();
    }

    fn layout(&mut self) {
        let size = self.w.root.bounds().size;
        let (w, h) = (size.width, size.height);
        let fullscreen = self.w.window.styleMask().contains(NSWindowStyleMask::FullScreen);
        let top = if fullscreen { 0.0 } else { self.w.title_h };
        // A private window says so at the left of the top bar.
        self.w.title.setHidden(!self.w.private || fullscreen);
        if self.w.private {
            set_text(&self.w.title, "Private");
            self.w.title.setTextColor(Some(&rgb(0xCC99CC, 1.0)));
            self.w.title.setAlignment(NSTextAlignment::Left);
            place(&self.w.title, 92.0, top / 2.0, 80.0);
        }
        self.w.spacebar.setHidden(fullscreen);
        self.w.spacebar.setFrame(rect(84.0, 0.0, w - 84.0, top));
        self.layout_spaces();
        let vertical = self.config.vertical_tabs;
        // The sidebar is either docked (the page makes room) or, when
        // hidden, floats over the page while the mouse is at the left edge.
        let panel_w = (self.config.sidebar_width as f64).clamp(160.0, 520.0).min(w * 0.6);
        let docked = vertical && self.config.sidebar_visible;
        let floating = vertical && !docked && self.w.peeking;
        let side_w = if docked { panel_w } else { 0.0 };
        self.w.tabbar.setHidden(vertical);
        // The title bar already ends with a gap; full screen has none.
        let tabs_y = if fullscreen { BAR_GAP } else { top };
        self.w.tabbar.setFrame(rect(0.0, tabs_y, w, PILL_H));
        let content_y = if !vertical { tabs_y + TAB_H } else { top };
        let content_h = h - content_y - STATUS_H;
        // The page sits inside the window as a card. The bars and a docked
        // sidebar bring some of the margin with them; the status bar all of it.
        let page_x = if docked { side_w } else { PAGE_GAP };
        let page_top = if content_y > 0.0 { 0.0 } else { PAGE_GAP };
        self.w.content.setFrame(rect(page_x, content_y + page_top, w - page_x - PAGE_GAP, content_h - page_top));
        // The sidebar slides in from the left edge and back out. Sliding
        // out, it stays on screen until the motion ends, then a follow-up
        // layout hides it.
        let shown = docked || floating;
        let sliding_in = self.in_motion && shown && !self.w.side_shown;
        let sliding_out = self.in_motion && !shown && self.w.side_shown;
        let side_x = if sliding_out { -panel_w } else { 0.0 };
        if sliding_out {
            let when = dispatch2::DispatchTime::NOW.time((MOTION * 1.1e9) as i64);
            let id = self.w.id;
            let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch_to(Some(id), Event::Layout));
        }
        self.w.side_shown = shown;
        self.w.sidebar.setHidden(!shown && !sliding_out);
        self.w.sidebar.setFrame(rect(side_x, content_y, panel_w, content_h));
        self.w.side_peek.setHidden(!floating && !(sliding_out && !self.w.side_peek.isHidden()));
        self.w.side_peek.setFrame(rect(side_x, content_y, panel_w, content_h));
        self.shape_peek(panel_w, content_h, page_top);
        if sliding_in {
            for view in [&*self.w.sidebar as &NSView, &self.w.side_peek] {
                Self::glide(view, -panel_w, false);
            }
        }
        self.w.side_resize.setHidden(!docked && !floating);
        self.w.side_resize.setFrame(rect(panel_w - 3.0, content_y, 7.0, content_h));
        self.w.side_edge.setHidden(!vertical || docked || floating);
        self.w.side_edge.setFrame(rect(0.0, content_y, 5.0, content_h));
        if self.w.pills_vertical != Some(vertical) {
            self.w.pills_vertical = Some(vertical);
            let parent: &NSView = if vertical { &self.w.strip } else { &self.w.tabbar };
            for tab in &self.w.tabs {
                parent.addSubview(&tab.view.pill);
            }
            for fv in &self.w.folder_views {
                parent.addSubview(&fv.row);
            }
            parent.addSubview(&self.w.folder_rule);
            parent.addSubview(&self.w.folder_add);
            if let Some((_, field)) = &self.w.naming {
                parent.addSubview(field);
            }
        }
        if let Some(tab) = self.w.tabs.get(self.w.active) {
            tab.web.setFrame(self.w.content.bounds());
        }
        self.w.status.setFrame(rect(0.0, h - STATUS_H, w, STATUS_H));

        // Tabs.
        let order = self.display_order(false);
        let n = order.len().max(1) as f64;
        // In the top bar, folder chips take their room before the tabs.
        let chip_w = |fv: &FolderView| (28.0 + fv.name.fittingSize().width.ceil() + 24.0).min(176.0);
        let chips: f64 = self.w.folders.iter().zip(&self.w.folder_views).filter(|(f, _)| f.space == self.w.space).map(|(_, fv)| chip_w(fv) + 4.0).sum();
        // (The new-folder button and the divider are always there.)
        let avail = w - 16.0 - 32.0 - chips - 30.0 - 9.0;
        let (pill_w, ph) = if vertical {
            ((panel_w - 16.0).max(40.0), SIDE_ROW_H)
        } else {
            (((avail - (n - 1.0) * 4.0) / n).clamp(36.0, TAB_MAX_W).floor(), PILL_H)
        };
        let y = 0.0;
        let mut x = 8.0;
        for tab in &self.w.tabs {
            tab.view.pill.setHidden(true);
        }
        for fv in &self.w.folder_views {
            fv.row.setHidden(true);
        }
        self.w.rows.clear();
        let hint = |t: usize| order.iter().position(|&o| o == t).filter(|p| *p < 8).map(|p| format!("⌘{}", p + 1)).unwrap_or_default();
        if vertical {
            // New Folder, the folders, a divider, New Tab and the loose tabs.
            let mut row_y = 8.0;
            self.w.folder_add.setFrame(rect(8.0, row_y, pill_w, 28.0));
            self.w.folder_add_icon.setFrame(rect(8.0, 6.0, 16.0, 16.0));
            self.w.folder_add_text.setHidden(false);
            place(&self.w.folder_add_text, 30.0, 14.0, pill_w - 40.0);
            row_y += 30.0;
            for (fi, f) in self.w.folders.iter().enumerate() {
                if f.space != self.w.space {
                    continue;
                }
                if let Some(fv) = self.w.folder_views.get(fi) {
                    fv.row.setHidden(false);
                    fv.row.setFrame(rect(8.0, row_y, pill_w, 28.0));
                    fv.chevron.setImage(symbol_image(if f.open { "chevron.down" } else { "chevron.right" }, 8.5).as_deref());
                    fv.icon.setFrame(rect(8.0, 6.0, 16.0, 16.0));
                    fv.chevron.setFrame(rect(pill_w - 25.0, 6.0, 16.0, 16.0));
                    place(&fv.name, 30.0, 14.0, pill_w - 60.0);
                }
                self.w.rows.push((row_y, 30.0, RowTarget::Folder(f.id)));
                row_y += 30.0;
                if f.open {
                    for &t in order.iter().filter(|&&t| self.w.tabs[t].folder == Some(f.id)) {
                        place_pill(&self.w.tabs[t].view, 22.0, row_y, pill_w - 14.0, ph, &hint(t));
                        self.w.rows.push((row_y, ph + 2.0, RowTarget::Tab(self.w.tabs[t].id)));
                        row_y += ph + 2.0;
                    }
                }
            }
            self.w.folder_rule.setHidden(false);
            self.w.folder_rule.setFrame(rect(16.0, row_y + 5.0, pill_w - 16.0, 1.0));
            row_y += 12.0;
            self.w.side_new.setFrame(rect(8.0, row_y, pill_w, SIDE_ROW_H));
            self.w.side_new_icon.setFrame(rect(8.0, (SIDE_ROW_H - 16.0) / 2.0, 16.0, 16.0));
            place(&self.w.side_new_text, 30.0, SIDE_ROW_H / 2.0, pill_w - 40.0);
            row_y += SIDE_ROW_H + 2.0;
            for &t in order.iter().filter(|&&t| self.w.tabs[t].folder.is_none()) {
                place_pill(&self.w.tabs[t].view, 8.0, row_y, pill_w, ph, &hint(t));
                self.w.rows.push((row_y, ph + 2.0, RowTarget::Tab(self.w.tabs[t].id)));
                row_y += ph + 2.0;
            }
            // macOS flashes the scroller as the sidebar appears, even with
            // nothing to scroll.
            self.w.sidebar.setHasVerticalScroller(row_y + 8.0 > content_h);
            self.w.strip.setFrame(rect(0.0, 0.0, panel_w, (row_y + 8.0).max(content_h)));
        } else {
            // Top bar: [new folder][folder chip][its tabs]… | loose tabs.
            self.w.folder_add.setFrame(rect(x, y, 26.0, PILL_H));
            self.w.folder_add_icon.setFrame(rect(0.0, 0.0, 26.0, PILL_H));
            self.w.folder_add_text.setHidden(true);
            x += 30.0;
            for (fi, f) in self.w.folders.iter().enumerate() {
                if f.space != self.w.space {
                    continue;
                }
                if let Some(fv) = self.w.folder_views.get(fi) {
                    let fw = chip_w(fv);
                    fv.row.setHidden(false);
                    fv.row.setFrame(rect(x, y, fw, PILL_H));
                    fv.chevron.setImage(symbol_image(if f.open { "chevron.down" } else { "chevron.right" }, 8.5).as_deref());
                    fv.icon.setFrame(rect(7.0, (PILL_H - 16.0) / 2.0, 16.0, 16.0));
                    fv.chevron.setFrame(rect(fw - 21.0, (PILL_H - 16.0) / 2.0, 16.0, 16.0));
                    place(&fv.name, 28.0, PILL_H / 2.0, fw - 50.0);
                    self.w.rows.push((x, fw + 4.0, RowTarget::Folder(f.id)));
                    x += fw + 4.0;
                }
                if f.open {
                    for &t in order.iter().filter(|&&t| self.w.tabs[t].folder == Some(f.id)) {
                        place_pill(&self.w.tabs[t].view, x, y, pill_w, ph, &hint(t));
                        self.w.rows.push((x, pill_w + 4.0, RowTarget::Tab(self.w.tabs[t].id)));
                        x += pill_w + 4.0;
                    }
                }
            }
            self.w.folder_rule.setHidden(false);
            self.w.folder_rule.setFrame(rect(x + 2.0, y + 6.0, 1.0, PILL_H - 12.0));
            x += 9.0;
            for &t in order.iter().filter(|&&t| self.w.tabs[t].folder.is_none()) {
                place_pill(&self.w.tabs[t].view, x, y, pill_w, ph, &hint(t));
                self.w.rows.push((x, pill_w + 4.0, RowTarget::Tab(self.w.tabs[t].id)));
                x += pill_w + 4.0;
            }
        }
        self.w.plus.setFrame(rect(x, y, 28.0, PILL_H));
        // A folder being named: the field lies over its name.
        if let Some((id, field)) = &self.w.naming {
            if let Some(fi) = self.w.folders.iter().position(|f| f.id == *id) {
                let fv = &self.w.folder_views[fi];
                let (row, name) = (fv.row.frame(), fv.name.frame());
                fv.name.setHidden(true);
                set_border(&fv.row, &rgb(ACCENT, 1.0), 1.5);
                // (An editable field sets its text 2 points in, like a label.)
                field.setFrame(rect(row.origin.x + name.origin.x, row.origin.y + name.origin.y, name.size.width + 4.0, name.size.height));
            }
        }

        // Status line.
        let by = ((STATUS_H - 22.0) / 2.0).floor();
        let cy = by + 11.0;
        let mut bx = 8.0;
        for b in [&self.w.back, &self.w.forward, &self.w.reload] {
            b.0.setFrame(rect(bx, by, 26.0, 22.0));
            b.1.setFrame(rect(0.0, 0.0, 26.0, 22.0));
            bx += 28.0;
        }
        let mut right = 8.0 + 34.0;
        self.w.hint.setFrame(rect(w - right, by, 34.0, 22.0));
        for b in self.w.ext_buttons.iter().rev() {
            right += 28.0;
            b.0.setFrame(rect(w - right, by, 26.0, 22.0));
            b.1.setFrame(rect(5.0, 3.0, 16.0, 16.0));
        }
        // Extensions and downloads are always in the bar; each says so
        // when it has nothing to show.
        right += 28.0;
        self.w.ext_all.0.setFrame(rect(w - right, by, 26.0, 22.0));
        self.w.ext_all.1.setFrame(rect(0.0, 0.0, 26.0, 22.0));
        right += 28.0;
        self.w.dl.button.setFrame(rect(w - right, by, 26.0, 22.0));
        self.w.dl.button_icon.setFrame(rect(0.0, 0.0, 26.0, 22.0));
        place(&self.w.hint_text, 0.0, 11.0, 34.0);
        let info_w = 230.0_f64.min((w - bx - right) * 0.4);
        place(&self.w.info, w - right - 10.0 - info_w, cy, info_w);
        let addr_w = w - bx - right - info_w - 28.0;
        self.w.address.setFrame(rect(bx + 4.0, by, addr_w, 22.0));
        place(&self.w.address_text, 8.0, 11.0, addr_w - 16.0);

        self.sync_ext();
        self.layout_palette();
        self.refresh();
        self.ink_layout();
        // Keep an open Settings window in step with changes made elsewhere.
        if let Some(ui) = self.settings.as_ref().filter(|ui| ui.window.isVisible()) {
            ui.sync(&self.config);
        }
    }

    fn layout_palette(&mut self) {
        let size = self.w.root.bounds().size;
        let p = &self.w.palette;
        p.scrim.setFrame(rect(0.0, 0.0, size.width, size.height));
        let n = p.items.len().min(ROWS);
        let w = PALETTE_W.min(size.width - 40.0);
        let h = INPUT_H + if n > 0 { 1.0 + 6.0 + n as f64 * ROW_H + 6.0 } else { 0.0 };
        let top = self.w.title_h + TAB_H + 56.0;
        p.panel.setFrame(rect(((size.width - w) / 2.0).round(), top.min((size.height - h - 20.0).max(0.0)), w, h));
        // The effect view is not flipped: lay it out from its top edge.
        p.fx.setFrame(rect(0.0, 0.0, w, h));
        // The window's ink, as if the box were a hole in the page.
        let at = p.panel.frame().origin;
        self.w.ink.cards[ink_ui::PALETTE].view.setFrame(rect(-at.x, at.y + h - size.height, size.width, size.height));
        let from_top = |y: f64, hh: f64| h - y - hh;
        p.glass.setFrame(rect(14.0, from_top(0.0, INPUT_H), 22.0, INPUT_H));
        let ih = p.input.fittingSize().height;
        let finding = p.mode == PaletteMode::Find;
        let count_w = if finding { 110.0 } else { 0.0 };
        p.input.setFrame(rect(44.0, from_top((INPUT_H - ih) / 2.0, ih).round(), w - 60.0 - count_w, ih));
        p.count.setHidden(!finding);
        let ch = p.count.fittingSize().height.max(14.0);
        p.count.setFrame(rect(w - count_w - 14.0, from_top((INPUT_H - ch) / 2.0, ch).round(), count_w, ch));
        p.rule.setFrame(rect(0.0, from_top(INPUT_H, 1.0), w, 1.0));
        p.rule.setHidden(n == 0);
        for (i, r) in p.rows.iter().enumerate() {
            let show = i < n;
            r.row.setHidden(!show);
            if !show {
                continue;
            }
            let item = &p.items[i];
            r.row.setFrame(rect(6.0, from_top(INPUT_H + 7.0 + i as f64 * ROW_H, ROW_H), w - 12.0, ROW_H));
            let rw = w - 12.0;
            set_text(&r.icon, item.icon());
            set_text(&r.title, &item.title);
            set_text(&r.detail, &item.detail);
            let detail_w = if item.detail.is_empty() { 0.0 } else { (rw * 0.42).min(r.detail.fittingSize().width + 4.0) };
            place(&r.icon, 8.0, ROW_H / 2.0, 22.0);
            place(&r.title, 38.0, ROW_H / 2.0, rw - 38.0 - detail_w - 20.0);
            place(&r.detail, rw - detail_w - 12.0, ROW_H / 2.0, detail_w);
        }
        self.paint_rows();
    }

    fn paint_rows(&self) {
        for (i, r) in self.w.palette.rows.iter().enumerate() {
            let on = i == self.w.palette.selected;
            let inked = self.w.ink.tone.is_some();
            set_bg(&r.row, &*if inked { self.tab_fill(on, false) } else { white(if on { 0.10 } else { 0.0 }) });
            r.icon.setTextColor(Some(&*if on && !inked { rgb(ACCENT, 1.0) } else { self.tab_tone(on, MUTED) }));
            r.title.setTextColor(Some(&self.tab_tone(on, TEXT)));
            r.detail.setTextColor(Some(&self.tab_tone(on, MUTED)));
        }
    }

    /// Color the palette like the rest of the chrome.
    fn tint_palette(&self) {
        let p = &self.w.palette;
        // Also what the caret and selected text are drawn for.
        let name = unsafe { if self.w.ink.tone == Some(true) { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
        p.fx.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        p.glass.setContentTintColor(Some(&self.tone(MUTED)));
        p.input.setTextColor(Some(&self.tone(TEXT)));
        p.count.setTextColor(Some(&self.tone(MUTED)));
        set_bg(&p.rule, &self.wash(0.08));
        self.paint_rows();
    }

    fn paint_tabs(&self) {
        for (i, tab) in self.w.tabs.iter().enumerate() {
            let v = &tab.view;
            let active = i == self.w.active;
            let hover = self.w.hover_tab == Some(tab.id);
            set_bg(&v.pill, &self.tab_fill(active, hover));
            let title = if !tab.title.is_empty() {
                tab.title.clone()
            } else if !tab.url.is_empty() {
                omnibox::display_url(&tab.url)
            } else {
                "New Tab".into()
            };
            if v.title.stringValue().to_string() != title {
                set_text(&v.title, &title);
            }
            v.title.setTextColor(Some(&self.tab_tone(active, if active { TEXT } else { MUTED })));
            v.hint.setTextColor(Some(&self.tab_tone(active, FAINT)));
            v.close_icon.setContentTintColor(Some(&self.tab_tone(active, MUTED)));
            // The ⌘N hint and the × share one slot.
            let show_close = hover || (active && self.w.tabs.len() > 1 && hover);
            v.close.setHidden(!show_close);
            v.hint.setHidden(show_close || v.title.isHidden());
            match self.icons.get(&tab.icon_url) {
                Some(img) => {
                    v.icon.setImage(Some(img));
                    v.icon.setContentTintColor(None);
                }
                None => {
                    v.icon.setImage(self.globe.as_deref());
                    v.icon.setContentTintColor(Some(&self.tab_tone(active, FAINT)));
                }
            }
        }
    }

    fn refresh(&mut self) {
        self.sync_clear();
        self.paint_tabs();
        self.refresh_status();
    }

    fn refresh_status(&mut self) {
        let Some(tab) = self.w.tabs.get(self.w.active) else { return };
        set_text(&self.w.address_text, &omnibox::display_url(&tab.url));
        let (can_back, can_fwd) = unsafe { (tab.web.canGoBack(), tab.web.canGoForward()) };
        self.w.back.1.setContentTintColor(Some(&*if can_back { self.tone(MUTED) } else { self.tone(FAINT).colorWithAlphaComponent(0.4) }));
        self.w.forward.1.setContentTintColor(Some(&*if can_fwd { self.tone(MUTED) } else { self.tone(FAINT).colorWithAlphaComponent(0.4) }));
        self.w.reload.1.setImage(symbol_image(if tab.loading { "xmark" } else { "arrow.clockwise" }, 10.5).as_deref());

        let mut parts: Vec<String> = Vec::new();
        // Running downloads: the first by name, the rest as a count.
        let downloading = self.downloading.values().next().map(|d| {
            let more = self.downloading.len() - 1;
            format!("↓ {} {}{}", palette::truncate(&d.name, 24), d.progress(), if more > 0 { format!(" +{more}") } else { String::new() })
        });
        if !self.w.notice.is_empty() {
            parts.extend(downloading);
            parts.push(self.w.notice.clone());
        } else {
            if let Some(v) = &self.update {
                parts.push(format!("↑ {v}"));
            }
            parts.extend(downloading);
            if (tab.zoom - 1.0).abs() > 0.01 {
                parts.push(format!("{:.0}%", tab.zoom * 100.0));
            }
            if tab.blocked > 0 {
                parts.push(format!("{} blocked", tab.blocked));
            }
            if tab.loading {
                parts.push("loading".into());
            } else if let Some(ms) = tab.load_ms {
                parts.push(if ms >= 1000 { format!("{:.2} s", ms as f64 / 1000.0) } else { format!("{ms} ms") });
            }
            let n = self.w.tabs.iter().filter(|t| t.space == self.w.space).count();
            parts.push(format!("{n} tab{}", if n == 1 { "" } else { "s" }));
        }
        set_text(&self.w.info, &parts.join("  ·  "));

        // Progress hairline along the top of the page, between its corners.
        let show = tab.loading && tab.progress < 1.0;
        self.w.progress.setHidden(!show);
        if show {
            let f = self.w.content.frame();
            self.w.progress.setFrame(rect(f.origin.x + PAGE_RADIUS, f.origin.y, ((f.size.width - 2.0 * PAGE_RADIUS) * tab.progress.max(0.08)).round(), 2.0));
        }
    }

    fn save_session(&self) {
        let f = self.w.window.frame();
        let session = Session {
            urls: self.w.tabs.iter().map(|t| t.url.clone()).filter(|u| !u.is_empty()).collect(),
            titles: self.w.tabs.iter().filter(|t| !t.url.is_empty()).map(|t| t.title.clone()).collect(),
            active: self.w.active,
            bounds: Some([f.origin.x as i32, f.origin.y as i32, f.size.width as i32, f.size.height as i32]),
        };
        // A private window is never written down.
        let Some(dir) = self.w.dir.clone() else { return };
        let _ = std::fs::create_dir_all(&dir);
        session.save(&dir);
        let file = SpacesFile {
            spaces: self.w.spaces.clone(),
            active: self.w.space,
            tab_spaces: self.w.tabs.iter().filter(|t| !t.url.is_empty()).map(|t| t.space).collect(),
            tab_icons: self.w.tabs.iter().filter(|t| !t.url.is_empty()).map(|t| t.icon_url.clone()).collect(),
            folders: self.w.folders.clone(),
            tab_folders: self.w.tabs.iter().filter(|t| !t.url.is_empty()).map(|t| t.folder).collect(),
            tab_homes: self.w.tabs.iter().filter(|t| !t.url.is_empty()).map(|t| t.home.clone()).collect(),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&file) {
            let _ = std::fs::write(dir.join("spaces.json"), bytes);
        }
    }

    // ---- spaces -----------------------------------------------------------

    /// Indices of the tabs in the current space, in order.
    fn visible(&self) -> Vec<usize> {
        self.display_order(false)
    }

    /// Tabs of the current space in the order they are shown: folder by
    /// folder, then the loose ones. `all` includes collapsed folders.
    fn display_order(&self, all: bool) -> Vec<usize> {
        let here = |t: &usize| self.w.tabs[*t].space == self.w.space;
        let known = |f: u32| self.w.folders.iter().any(|d| d.id == f && d.space == self.w.space);
        let mut out = Vec::new();
        for f in self.w.folders.iter().filter(|f| f.space == self.w.space && (all || f.open)) {
            out.extend((0..self.w.tabs.len()).filter(here).filter(|&t| self.w.tabs[t].folder == Some(f.id)));
        }
        out.extend((0..self.w.tabs.len()).filter(here).filter(|&t| self.w.tabs[t].folder.map(|f| !known(f)).unwrap_or(true)));
        out
    }

    // ---- folders and dragging -------------------------------------------

    fn rebuild_folder_views(&mut self) {
        for fv in self.w.folder_views.drain(..) {
            fv.row.removeFromSuperview();
        }
        for f in &self.w.folders {
            let row = DimView::new(self.mtm, Role::Folder, f.id);
            set_radius(&row, 7.0);
            let icon = symbol(self.mtm, "folder.fill", 11.0, &self.tone(MUTED));
            let chevron = symbol(self.mtm, "chevron.right", 8.5, &self.tone(FAINT));
            let name = label(self.mtm, &f.name, &font(12.0, false, true), &self.tone(if self.w.ink.tone.is_some() { TEXT } else { MUTED }));
            row.addSubview(&icon);
            row.addSubview(&chevron);
            row.addSubview(&name);
            self.w.strip.addSubview(&row);
            self.w.folder_views.push(FolderView { row, icon, chevron, name });
        }
        // Layout moves the rows to whichever tab strip is showing.
        self.w.pills_vertical = None;
    }

    fn new_folder(&mut self, name: &str) -> u32 {
        let id = self.next_folder;
        self.next_folder += 1;
        let name = if name.trim().is_empty() { "New Folder".to_string() } else { name.trim().to_string() };
        self.w.folders.push(FolderDef { id, name, space: self.w.space, open: true });
        self.rebuild_folder_views();
        self.layout();
        self.save_session();
        id
    }

    fn delete_folder(&mut self, id: u32) {
        for tab in &mut self.w.tabs {
            if tab.folder == Some(id) {
                tab.folder = None;
                tab.home = None;
            }
        }
        self.w.folders.retain(|f| f.id != id);
        self.rebuild_folder_views();
        self.layout();
        self.save_session();
    }

    /// Put a tab in a folder (keeping its current address) or take it out.
    fn set_folder(&mut self, i: usize, folder: Option<u32>) {
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        if tab.folder == folder {
            return;
        }
        tab.folder = folder;
        tab.home = folder.map(|_| tab.url.clone()).filter(|u| !u.is_empty());
        tab.home_title = folder.map(|_| tab.title.clone()).filter(|t| !t.is_empty());
        if let Some(f) = self.w.folders.iter_mut().find(|f| Some(f.id) == folder) {
            f.open = true;
        }
    }

    /// Move the tab at `from` so it sits where `to` is, keeping the active
    /// tab active.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.w.tabs.len() || to >= self.w.tabs.len() {
            return;
        }
        let active = self.w.tabs.get(self.w.active).map(|t| t.id);
        let tab = self.w.tabs.remove(from);
        self.w.tabs.insert(to, tab);
        if let Some(i) = active.and_then(|id| self.index_of(id)) {
            self.w.active = i;
        }
    }

    /// Live reorder while a tab is dragged; folders accept drops.
    fn tab_drag(&mut self, id: u32, x: f64, y: f64, done: bool) {
        if done {
            self.w.drag_origin = None;
            if let Some(ghost) = self.w.drag_ghost.take() {
                self.w.window.removeChildWindow(&ghost);
                ghost.orderOut(None);
            }
            if let Some(i) = self.index_of(id) {
                self.w.tabs[i].view.pill.setAlphaValue(1.0);
            }
            if std::mem::take(&mut self.w.dragging) {
                // Dropped on a space in the top bar, or on another window?
                let inside = |p: NSPoint, f: NSRect, pad: f64| p.x >= f.origin.x - pad && p.x <= f.origin.x + f.size.width + pad && p.y >= f.origin.y - pad && p.y <= f.origin.y + f.size.height + pad;
                let chip = self.w.drop_space.take();
                if chip.is_some() {
                    self.layout_spaces();
                }
                let screen = self.w.window.convertPointToScreen(NSPoint::new(x, y));
                let other = if inside(screen, self.w.window.frame(), 0.0) { None } else { self.others.iter().find(|w| inside(screen, w.window.frame(), 0.0)).map(|w| w.id) };
                match (self.index_of(id), chip, other) {
                    (Some(i), Some(space), _) => self.move_tab_to_space(i, space),
                    (Some(i), None, Some(window)) => self.move_tab_to_window(i, Some(window)),
                    _ => self.save_session(),
                }
            }
            return;
        }
        let Some((ox, oy)) = self.w.drag_origin else {
            self.w.drag_origin = Some((x, y));
            return;
        };
        if !self.w.dragging && (x - ox).abs() < 5.0 && (y - oy).abs() < 5.0 {
            return;
        }
        self.w.dragging = true;
        let Some(i) = self.index_of(id) else { return };
        // The pointer carries a picture of the tab; its slot in the strip
        // is dimmed to show where it will land.
        let at = self.w.root.convertPoint_fromView(NSPoint::new(x, y), None);
        if self.w.drag_ghost.is_none() {
            let pill = &self.w.tabs[i].view.pill;
            let bounds = pill.bounds();
            if let Some(rep) = pill.bitmapImageRepForCachingDisplayInRect(bounds) {
                pill.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
                let image = NSImage::initWithSize(NSImage::alloc(), bounds.size);
                image.addRepresentation(&rep);
                let view = NSImageView::new(self.mtm);
                view.setImage(Some(&image));
                set_bg(&view, &rgb(0x2A2F3A, 1.0));
                set_radius(&view, 7.0);
                // The picture rides in a small window of its own, so it can
                // follow the pointer past the edges of this one.
                let frame = self.w.window.convertRectToScreen(pill.convertRect_toView(bounds, None));
                let ghost = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(self.mtm), frame, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false) };
                unsafe { ghost.setReleasedWhenClosed(false) };
                ghost.setOpaque(false);
                ghost.setBackgroundColor(Some(&NSColor::clearColor()));
                ghost.setHasShadow(false);
                ghost.setIgnoresMouseEvents(true);
                // See-through, so what it is held over stays readable.
                ghost.setAlphaValue(0.55);
                ghost.setContentView(Some(&view));
                // Hold it where it was grabbed (the mouse-down point).
                let down = self.w.window.convertPointToScreen(NSPoint::new(ox, oy));
                self.w.drag_grab = (down.x - frame.origin.x, down.y - frame.origin.y);
                unsafe { self.w.window.addChildWindow_ordered(&ghost, NSWindowOrderingMode::Above) };
                self.w.drag_ghost = Some(ghost);
            }
            self.w.tabs[i].view.pill.setAlphaValue(0.3);
        }
        if let Some(ghost) = &self.w.drag_ghost {
            let p = self.w.window.convertPointToScreen(NSPoint::new(x, y));
            ghost.setFrameOrigin(NSPoint::new(p.x - self.w.drag_grab.0, p.y - self.w.drag_grab.1));
        }
        // Held over the top bar, the space under the pointer lights up as
        // the place the tab will go; the tab strip is left alone meanwhile.
        // Past the window's edge nothing is a target.
        let size = self.w.root.bounds().size;
        let outside = at.x < 0.0 || at.y < 0.0 || at.x > size.width || at.y > size.height;
        let over_bar = !outside && at.y < self.w.title_h;
        let target = if over_bar {
            let p = self.w.spacebar.convertPoint_fromView(NSPoint::new(x, y), None);
            // Generous sideways, so a space is easy to hit.
            self.w.space_chips.iter().position(|c| {
                let f = c.chip.frame();
                p.x >= f.origin.x - 4.0 && p.x <= f.origin.x + f.size.width + 4.0
            })
        } else {
            None
        };
        if target != self.w.drop_space {
            self.w.drop_space = target;
            self.animated(|a| a.layout_spaces());
            if target.is_some() {
                self.tap(NSHapticFeedbackPattern::Alignment);
            }
        }
        if over_bar || outside {
            return;
        }
        let vertical = self.config.vertical_tabs;
        // Pointer along the tab strip's axis.
        let p = if vertical { self.w.strip.convertPoint_fromView(NSPoint::new(x, y), None).y } else { self.w.tabbar.convertPoint_fromView(NSPoint::new(x, y), None).x };
        let hit = self.w.rows.iter().find(|r| p >= r.0 && p < r.0 + r.1).map(|r| r.2);
        match hit {
            Some(RowTarget::Tab(other)) if other != id => {
                let Some(t) = self.index_of(other) else { return };
                let folder = self.w.tabs[t].folder;
                self.set_folder(i, folder);
                self.move_tab(i, t);
            }
            Some(RowTarget::Folder(f)) if self.w.tabs[i].folder != Some(f) => {
                self.set_folder(i, Some(f));
                let last = self.w.tabs.len() - 1;
                self.move_tab(i, last);
            }
            None => {
                // Past everything: a loose tab at the end.
                let bottom = self.w.rows.last().map(|r| r.0 + r.1).unwrap_or(0.0);
                if p < bottom || (self.w.tabs[i].folder.is_none() && i == self.w.tabs.len() - 1) {
                    return;
                }
                self.set_folder(i, None);
                let last = self.w.tabs.len() - 1;
                self.move_tab(i, last);
            }
            _ => return,
        }
        // The other tabs glide out of the way, with a tick for each slot.
        self.animated(|a| a.layout());
        self.tap(NSHapticFeedbackPattern::Alignment);
    }

    /// Name a folder where it stands: its name becomes a field, with all of
    /// it selected. Return, or a click elsewhere, keeps what was typed.
    fn name_folder(&mut self, id: u32) {
        self.finish_naming(true);
        let Some(f) = self.w.folders.iter().find(|f| f.id == id) else { return };
        let field = NSTextField::new(self.mtm);
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&font(12.0, false, true)));
        field.setTextColor(Some(&self.tone(TEXT)));
        field.setUsesSingleLineMode(true);
        if let Some(cell) = field.cell() {
            cell.setScrollable(true);
        }
        set_text(&field, &f.name);
        field.setTag(NAMING + id as isize);
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*self.handler))) };
        let parent: &NSView = if self.config.vertical_tabs { &self.w.strip } else { &self.w.tabbar };
        parent.addSubview(&field);
        // A hidden sidebar comes out for it.
        if self.config.vertical_tabs && !self.config.sidebar_visible {
            self.w.peeking = true;
        }
        self.w.naming = Some((id, field.clone()));
        self.layout();
        field.scrollRectToVisible(field.bounds());
        self.w.window.makeFirstResponder(Some(&field));
        if let Some(editor) = field.currentEditor() {
            unsafe { editor.selectAll(None) };
        }
    }

    fn finish_naming(&mut self, keep: bool) {
        let Some((id, field)) = self.w.naming.take() else { return };
        let typed = field.stringValue().to_string();
        // Back to the page, unless something else already has the keyboard.
        let focused = field.currentEditor().is_some();
        field.removeFromSuperview();
        if let (true, Some(tab)) = (focused, self.w.tabs.get(self.w.active)) {
            self.w.window.makeFirstResponder(Some(&tab.web));
        }
        let Some(fi) = self.w.folders.iter().position(|f| f.id == id) else { return };
        if keep && !typed.trim().is_empty() {
            self.w.folders[fi].name = typed.trim().to_string();
        }
        let fv = &self.w.folder_views[fi];
        set_text(&fv.name, &self.w.folders[fi].name);
        fv.name.setHidden(false);
        set_border(&fv.row, &rgb(0, 0.0), 0.0);
        self.layout();
        self.save_session();
    }

    fn rename_folder(&mut self, id: u32, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        if let Some(fi) = self.w.folders.iter().position(|f| f.id == id) {
            self.w.folders[fi].name = name.trim().to_string();
            set_text(&self.w.folder_views[fi].name, name.trim());
            self.layout();
            self.save_session();
        }
    }

    fn prompt(&self, title: &str, current: &str) -> Option<String> {
        let alert = NSAlert::new(self.mtm);
        alert.setMessageText(&ns(title));
        alert.addButtonWithTitle(ns_string!("OK"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        let field = NSTextField::textFieldWithString(&ns(current), self.mtm);
        field.setFrame(rect(0.0, 0.0, 240.0, 24.0));
        alert.setAccessoryView(Some(&field));
        alert.window().setInitialFirstResponder(Some(&field));
        (alert.runModal() == NSAlertFirstButtonReturn).then(|| field.stringValue().to_string())
    }

    /// Right-click menus for tabs and folders. Tags are `id << 8 | code`.
    fn item_context_menu(&mut self, role: Role, id: u32) {
        let mtm = self.mtm;
        let menu = NSMenu::new(mtm);
        let add = |title: &str, code: isize| {
            let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), Some(sel!(spaceMenu:)), ns_string!("")) };
            unsafe { it.setTarget(Some(&self.handler)) };
            it.setTag(((id as isize) << 8) | code);
            menu.addItem(&it);
        };
        let view: Retained<NSView> = if role == Role::Folder {
            add("Rename Folder", 30);
            add("Delete Folder", 31);
            let Some(fi) = self.w.folders.iter().position(|f| f.id == id) else { return };
            Retained::into_super(self.w.folder_views[fi].row.clone())
        } else {
            let Some(i) = self.index_of(id) else { return };
            if self.w.tabs[i].folder.is_some() {
                add("Remove from Folder", 21);
            }
            add("New Folder with This Tab", 22);
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            // "Move To ▸": the other spaces of this window, then windows.
            let moves = NSMenu::new(mtm);
            let add_move = |title: &str, code: isize| {
                let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), Some(sel!(spaceMenu:)), ns_string!("")) };
                unsafe { it.setTarget(Some(&self.handler)) };
                it.setTag(((id as isize) << 8) | code);
                moves.addItem(&it);
            };
            let here = self.w.tabs[i].space;
            for (n, space) in self.w.spaces.iter().enumerate().filter(|(n, _)| *n != here).take(20) {
                add_move(&space.name, 40 + n as isize);
            }
            if moves.numberOfItems() > 0 {
                moves.addItem(&NSMenuItem::separatorItem(mtm));
            }
            for (k, _) in self.others.iter().enumerate().filter(|(_, w)| w.private == self.w.private).take(20) {
                add_move(&format!("Window {}", k + 2), 70 + k as isize);
            }
            add_move("New Window", 60);
            let holder = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), ns_string!("Move To"), None, ns_string!("")) };
            holder.setSubmenu(Some(&moves));
            menu.addItem(&holder);
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            add("Close Tab", 20);
            Retained::into_super(self.w.tabs[i].view.pill.clone())
        };
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(12.0, view.bounds().size.height), Some(&view));
    }

    fn rebuild_space_chips(&mut self) {
        for c in self.w.space_chips.drain(..) {
            c.chip.removeFromSuperview();
        }
        for (i, s) in self.w.spaces.iter().enumerate() {
            let chip = DimView::new(self.mtm, Role::Space, i as u32);
            let dot = NSView::new(self.mtm);
            dot.setWantsLayer(true);
            let name = label(self.mtm, &s.name, &font(11.5, false, true), &self.tone(TEXT));
            chip.addSubview(&dot);
            chip.addSubview(&name);
            self.w.spacebar.addSubview(&chip);
            self.w.space_chips.push(SpaceChip { chip, dot, name });
        }
    }

    /// Dots when idle; named chips (and a +) while the mouse is on the bar.
    /// The spaces in the top bar: a chip for each (dot and name), then +.
    fn layout_spaces(&self) {
        let bar = self.w.spacebar.bounds().size;
        let (h, gap) = (20.0, 4.0);
        let widths: Vec<f64> = self.w.space_chips.iter().map(|c| 8.0 + 8.0 + 6.0 + c.name.fittingSize().width.ceil() + 8.0).collect();
        let total: f64 = widths.iter().sum::<f64>() + gap * widths.len() as f64 + 22.0;
        // Centred on the window, not on the bar (which starts after the
        // traffic lights).
        let window_w = bar.width + 84.0;
        let mut x = ((window_w - total) / 2.0 - 84.0).max(4.0).round();
        let y = ((bar.height - h) / 2.0).round();
        for (i, c) in self.w.space_chips.iter().enumerate() {
            let active = i == self.w.space;
            // A dragged tab held over a space: that is where it will land.
            let target = self.w.drop_space == Some(i);
            let color = self.w.spaces.get(i).map(|s| s.color).unwrap_or(MUTED);
            c.chip.setFrame(rect(x, y, widths[i], h));
            set_radius(&c.chip, h / 2.0);
            if target {
                set_bg(&c.chip, &rgb(color, 0.34));
            } else {
                set_bg(&c.chip, &self.wash(if active { 0.12 } else { 0.0 }));
            }
            c.dot.setFrame(rect(8.0, (h - 8.0) / 2.0, 8.0, 8.0));
            set_radius(&c.dot, 4.0);
            // The current space is lit; the others are dimmed.
            set_bg(&c.dot, &rgb(color, if active || target { 1.0 } else { 0.6 }));
            c.name.setHidden(false);
            c.name.setTextColor(Some(&self.tone(if active || target { TEXT } else { MUTED })));
            place(&c.name, 22.0, h / 2.0, widths[i] - 28.0);
            x += widths[i] + gap;
        }
        self.w.space_add.setHidden(false);
        self.w.space_add.setFrame(rect(x, y, 22.0, h));
        self.w.space_add_icon.setFrame(rect(0.0, 0.0, 22.0, h));
    }

    fn switch_space(&mut self, i: usize) {
        if i >= self.w.spaces.len() || i == self.w.space {
            return;
        }
        self.close_ink();
        self.finish_naming(true);
        let forward = i > self.w.space;
        self.w.space = i;
        let last = self.w.space_last.get(&i).and_then(|id| self.index_of(*id)).filter(|&t| self.w.tabs[t].space == i);
        match last.or_else(|| self.w.tabs.iter().position(|t| t.space == i)) {
            Some(t) => self.activate(t),
            None => {
                // An empty space starts with a fresh tab.
                let t = self.insert_tab(None);
                self.activate(t);
                self.show_start_page();
            }
        }
        // The spaces' colors fade over; the incoming page and tabs slide in a
        // short way from the side they came from, fading up. The tabs are in
        // place before that: a new one would grow out of the corner.
        self.animated(|a| a.layout_spaces());
        self.layout();
        if self.motion() {
            let shift = if forward { 28.0 } else { -28.0 };
            if let Some(tab) = self.w.tabs.get(self.w.active) {
                Self::glide(&tab.web, shift, true);
            }
            let strip: &NSView = if self.config.vertical_tabs { &self.w.strip } else { &self.w.tabbar };
            Self::glide(strip, shift / 2.0, true);
        }
        self.save_session();
    }

    fn new_space(&mut self, name: &str) {
        let color = SPACE_COLORS[self.w.spaces.len() % SPACE_COLORS.len()].1;
        let name = if name.trim().is_empty() { format!("Space {}", self.w.spaces.len() + 1) } else { name.trim().to_string() };
        self.w.spaces.push(SpaceDef { name, color, ink: None });
        let was: Vec<f64> = self.w.space_chips.iter().map(|c| c.chip.frame().origin.x).collect();
        let add = self.w.space_add.frame().origin.x;
        self.rebuild_space_chips();
        // The chips are new views: put them in place before anything is
        // animated, or they would all fly in from the bar's left end.
        self.layout_spaces();
        if self.motion() {
            // The others make room, and the new one fades in where it stays.
            for (i, c) in self.w.space_chips.iter().enumerate() {
                match was.get(i) {
                    Some(x) => Self::glide(&c.chip, x - c.chip.frame().origin.x, false),
                    None => Self::glide(&c.chip, 0.0, true),
                }
            }
            Self::glide(&self.w.space_add, add - self.w.space_add.frame().origin.x, false);
        }
        self.switch_space(self.w.spaces.len() - 1);
    }

    fn delete_space(&mut self, i: usize) {
        if self.w.spaces.len() < 2 || i >= self.w.spaces.len() {
            return;
        }
        self.close_ink();
        // Its tabs move to the neighbouring space rather than being closed.
        let to = if i == 0 { 0 } else { i - 1 };
        for tab in &mut self.w.tabs {
            if tab.space == i {
                tab.space = to;
            } else if tab.space > i {
                tab.space -= 1;
            }
        }
        for f in &mut self.w.folders {
            if f.space == i {
                f.space = to;
            } else if f.space > i {
                f.space -= 1;
            }
        }
        let gone = self.w.spaces.remove(i);
        if let Some(ink) = &gone.ink {
            self.drop_ink(ink);
        }
        self.w.space_last.clear();
        self.w.space = self.w.tabs.get(self.w.active).map(|t| t.space).unwrap_or(0);
        self.rebuild_space_chips();
        self.layout();
        self.save_session();
    }

    fn rename_space(&mut self, i: usize, name: &str) {
        if let (Some(s), false) = (self.w.spaces.get_mut(i), name.trim().is_empty()) {
            s.name = name.trim().to_string();
            if let Some(c) = self.w.space_chips.get(i) {
                set_text(&c.name, &s.name);
            }
            self.layout_spaces();
            self.save_session();
        }
    }

    /// Right-click on a space: rename, recolor, delete.
    fn space_context_menu(&mut self, i: usize) {
        let Some(chip) = self.w.space_chips.get(i).map(|c| c.chip.clone()) else { return };
        let mtm = self.mtm;
        let menu = NSMenu::new(mtm);
        let add = |title: &str, code: isize, image: Option<Retained<NSImage>>, on: bool| {
            let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &ns(title), Some(sel!(spaceMenu:)), ns_string!("")) };
            unsafe { it.setTarget(Some(&self.handler)) };
            it.setTag(((i as isize) << 8) | code);
            it.setImage(image.as_deref());
            it.setState(if on { 1 } else { 0 });
            menu.addItem(&it);
        };
        add("Rename…", 0, None, false);
        add("Ink Theme…", 5, None, false);
        if self.w.spaces[i].ink.is_some() {
            add("Remove Ink Theme", 6, None, false);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for (c, (name, color)) in SPACE_COLORS.iter().enumerate() {
            let swatch = NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("circle.fill"), None).and_then(|img| {
                let colors = NSArray::from_retained_slice(&[rgb(*color, 1.0)]);
                img.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPaletteColors(&colors))
            });
            add(name, 10 + c as isize, swatch, self.w.spaces[i].color == *color);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("New Space", 2, None, false);
        if self.w.spaces.len() > 1 {
            add("Delete Space", 1, None, false);
        }
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, chip.bounds().size.height + 6.0), Some(&chip));
    }

    fn space_menu_action(&mut self, tag: isize) {
        let (i, code) = ((tag >> 8) as usize, tag & 0xFF);
        let id = i as u32;
        match code {
            0 => {
                let Some(current) = self.w.spaces.get(i).map(|s| s.name.clone()) else { return };
                if let Some(name) = self.prompt("Rename Space", &current) {
                    self.rename_space(i, &name);
                }
            }
            // Tab menu.
            20 => {
                if let Some(t) = self.index_of(id) {
                    self.remove_tab(t);
                }
            }
            21 => {
                if let Some(t) = self.index_of(id) {
                    self.set_folder(t, None);
                    self.layout();
                    self.save_session();
                }
            }
            c if (40..60).contains(&c) => {
                if let Some(t) = self.index_of(id) {
                    self.move_tab_to_space(t, (c - 40) as usize);
                }
            }
            60 => {
                if let Some(t) = self.index_of(id) {
                    self.move_tab_to_window(t, None);
                }
            }
            c if (70..90).contains(&c) => {
                let target = self.others.get((c - 70) as usize).map(|w| w.id);
                if let (Some(t), Some(target)) = (self.index_of(id), target) {
                    self.move_tab_to_window(t, Some(target));
                }
            }
            22 => {
                let f = self.new_folder("");
                if let Some(t) = self.index_of(id) {
                    self.set_folder(t, Some(f));
                    self.layout();
                    self.save_session();
                }
                self.name_folder(f);
            }
            // Folder menu.
            30 => {
                self.name_folder(id);
            }
            31 => self.delete_folder(id),
            23 => {
                let f = self.new_folder("");
                self.name_folder(f);
            }
            1 => self.delete_space(i),
            2 => self.new_space(""),
            3 => self.switch_space((self.w.space + 1) % self.w.spaces.len()),
            4 => self.switch_space((self.w.space + self.w.spaces.len() - 1) % self.w.spaces.len()),
            5 => {
                self.switch_space(i);
                self.open_ink();
            }
            6 => self.remove_ink(i),
            c if c >= 10 => {
                if let (Some(s), Some(color)) = (self.w.spaces.get_mut(i), SPACE_COLORS.get((c - 10) as usize)) {
                    s.color = color.1;
                    self.layout_spaces();
                    self.save_session();
                }
            }
            _ => {}
        }
    }

    /// Whether this is a browser window with more than one space.
    fn has_spaces(&self, window: isize) -> bool {
        std::iter::once(&self.w).chain(&self.others).any(|w| w.window.windowNumber() == window && w.spaces.len() > 1)
    }

    /// One switch per swipe: accumulate until it is clearly horizontal.
    fn space_scroll(&mut self, dx: f64, began: bool, gesture: bool, momentum: bool) {
        if momentum || self.w.spaces.len() < 2 {
            return;
        }
        if gesture {
            if began {
                self.w.swipe = 0.0;
                self.w.swiped = false;
            }
            self.w.swipe += dx;
            if self.w.swiped || self.w.swipe.abs() < 36.0 {
                return;
            }
            self.w.swiped = true;
        } else {
            // A mouse wheel has no gesture: one step per notch, rate-limited.
            if dx.abs() < 1.0 || self.w.last_wheel.elapsed().as_millis() < 250 {
                return;
            }
            self.w.last_wheel = Instant::now();
            self.w.swipe = dx;
        }
        let n = self.w.spaces.len();
        // Fingers moving left, or a wheel scrolling down (both negative),
        // bring in the next space.
        let next = if self.w.swipe < 0.0 { (self.w.space + 1).min(n - 1) } else { self.w.space.saturating_sub(1) };
        let was = self.w.space;
        self.switch_space(next);
        if gesture && self.w.space != was {
            self.tap(NSHapticFeedbackPattern::LevelChange);
        }
    }

    // ---- control socket -------------------------------------------------

    fn control(&mut self, req: &str, reply: Sender<String>) {
        let (verb, rest) = req.split_once(' ').unwrap_or((req, ""));
        let ok = r#"{"ok":true}"#.to_string();
        let out = match verb {
            "state" => self.state_json(),
            "open" | "open-bg" => {
                let url = omnibox::classify(rest).to_url();
                self.add_tab(Some(&url), None, verb == "open-bg");
                self.layout();
                ok
            }
            "cmd" => match Command::from_name(rest) {
                Some(cmd) => {
                    self.run(cmd);
                    ok
                }
                None => r#"{"ok":false,"error":"unknown command"}"#.into(),
            },
            "type" => {
                if self.w.palette.open {
                    let text = format!("{}{}", self.palette_text(), rest);
                    set_text(&self.w.palette.input, &text);
                    // Caret at the end, as after real typing.
                    if let Some(editor) = self.w.palette.input.currentEditor() {
                        editor.setSelectedRange(NSRange::new(text.encode_utf16().count(), 0));
                    }
                    self.palette_changed();
                    ok
                } else {
                    r#"{"ok":false,"error":"palette is closed"}"#.into()
                }
            }
            "key" => {
                let key = match rest {
                    "enter" => Some(Key::Enter(false)),
                    "shift+enter" => Some(Key::Enter(true)),
                    "esc" | "escape" => Some(Key::Escape),
                    "up" => Some(Key::Up),
                    "down" => Some(Key::Down),
                    _ => None,
                };
                match key {
                    Some(k) => {
                        self.palette_key(k);
                        ok
                    }
                    None => r#"{"ok":false,"error":"unknown key"}"#.into(),
                }
            }
            "click" => {
                let role = match rest.split(' ').next().unwrap_or("") {
                    "tab" => Some(Role::Tab),
                    "close" => Some(Role::TabClose),
                    "plus" => Some(Role::NewTab),
                    "back" => Some(Role::Back),
                    "forward" => Some(Role::Forward),
                    "reload" => Some(Role::Reload),
                    "address" => Some(Role::Address),
                    "ext" => Some(Role::ExtAction),
                    _ => None,
                };
                let index: usize = rest.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                let id = if role == Some(Role::ExtAction) { index as u32 } else { self.w.tabs.get(index).map(|t| t.id).unwrap_or(0) };
                match role {
                    Some(r) => {
                        self.click(r, id);
                        ok
                    }
                    None => r#"{"ok":false,"error":"unknown target"}"#.into(),
                }
            }
            "ext" => {
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, ""));
                match what {
                    "add" => self.parse_extension(arg, false, true),
                    "add-safari" => self.parse_extension(arg, true, true),
                    "toggle" => self.ext_menu_action(((arg.parse::<isize>().unwrap_or(0)) << 8) | 1),
                    "remove" => self.ext_menu_action(((arg.parse::<isize>().unwrap_or(0)) << 8) | 2),
                    // What extensions hear when the Mac sleeps.
                    "bridge" => self.ext_menu_action(5),
                    "panel" => self.toggle_ext_panel(),
                    "switch" => self.click(Role::ExtSwitch, arg.parse().unwrap_or(0)),
                    "open" => self.click(Role::ExtRow, arg.parse().unwrap_or(0)),
                    "cross" => self.click(Role::ExtRemove, arg.parse().unwrap_or(0)),
                    "lock" => {
                        crate::native::lock("test");
                    }
                    // Run a script in the popup on show, as a click there would.
                    "popup-eval" => {
                        let Some(web) = self.ext_popup.as_ref().and_then(|p| unsafe { p.popupWebView() }) else {
                            let _ = reply.send(r#"{"ok":false,"error":"no popup"}"#.into());
                            return;
                        };
                        let block = RcBlock::new(move |value: *mut AnyObject, err: *mut NSError| {
                            let text = match unsafe { (value.as_ref(), err.as_ref()) } {
                                (_, Some(e)) => format!("error: {}", e.localizedDescription()),
                                (Some(v), _) => v.downcast_ref::<NSString>().map(|s| s.to_string()).unwrap_or_else(|| format!("{v:?}")),
                                _ => String::new(),
                            };
                            let _ = reply.send(format!(r#"{{"ok":true,"value":{}}}"#, json(&text)));
                        });
                        unsafe { web.evaluateJavaScript_completionHandler(&ns(arg), Some(&block)) };
                        return;
                    }
                    _ => {}
                }
                ok
            }
            "settext" => {
                if self.w.palette.open {
                    set_text(&self.w.palette.input, rest);
                    self.palette_changed();
                }
                ok
            }
            "folder" => {
                let mut parts = rest.splitn(3, ' ');
                let (what, a1, a2) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let id: u32 = a1.parse().unwrap_or(0);
                match what {
                    "new" => {
                        self.new_folder(&format!("{a1} {a2}"));
                    }
                    "toggle" => self.click(Role::Folder, id),
                    "rename" => self.rename_folder(id, a2),
                    // Naming in place: folder name <id>, type <text>, end, cancel.
                    "name" => self.name_folder(id),
                    "type" => {
                        if let Some((_, field)) = &self.w.naming {
                            set_text(field, format!("{a1} {a2}").trim());
                        }
                        self.handle(Event::NameText);
                    }
                    "end" | "cancel" => self.finish_naming(what == "end"),
                    "delete" => self.delete_folder(id),
                    // folder put <tab index> <folder id | none>
                    "put" => {
                        self.set_folder(id as usize, a2.parse().ok());
                        self.layout();
                        self.save_session();
                    }
                    _ => {}
                }
                ok
            }
            "drag-hold" => {
                // drag-hold <tab index> <x> <y>: like drag-tab but the
                // button stays down (drag-tab ends it), to inspect the preview.
                let v: Vec<f64> = rest.split(' ').filter_map(|p| p.parse().ok()).collect();
                if let (Some(id), true) = (self.w.tabs.get(v.first().copied().unwrap_or(0.0) as usize).map(|t| t.id), v.len() >= 3) {
                    let h = self.w.root.bounds().size.height;
                    self.tab_drag(id, v[1] - 20.0, h - v[2] - 20.0, false);
                    self.tab_drag(id, v[1], h - v[2], false);
                }
                ok
            }
            "drag-tab" => {
                // drag-tab <tab index> <x> <y>  (window point, top-left origin)
                let v: Vec<f64> = rest.split(' ').filter_map(|p| p.parse().ok()).collect();
                let (Some(id), true) = (self.w.tabs.get(v.first().copied().unwrap_or(0.0) as usize).map(|t| t.id), v.len() >= 3) else {
                    let _ = reply.send(r#"{"ok":false,"error":"usage: drag-tab index x y"}"#.into());
                    return;
                };
                let h = self.w.root.bounds().size.height;
                self.tab_drag(id, v[1] - 20.0, h - v[2] - 20.0, false);
                self.tab_drag(id, v[1], h - v[2], false);
                self.tab_drag(id, v[1], h - v[2], true);
                ok
            }
            "space" => {
                let mut parts = rest.splitn(3, ' ');
                let (what, a1, a2) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let index: usize = a1.parse().unwrap_or(0);
                match what {
                    "new" => self.new_space(&format!("{a1} {a2}")),
                    "switch" => self.switch_space(index),
                    "rename" => self.rename_space(index, a2),
                    "delete" => self.delete_space(index),
                    "color" => self.space_menu_action(((index as isize) << 8) | (10 + a2.parse::<isize>().unwrap_or(0))),
                    "swipe" => {
                        let dx: f64 = a1.parse().unwrap_or(0.0);
                        self.space_scroll(dx / 2.0, true, true, false);
                        self.space_scroll(dx / 2.0, false, true, false);
                    }
                    "wheel" => self.space_scroll(wheel_step(0.0, a1.parse().unwrap_or(0.0), false), false, false, false),
                    _ => {}
                }
                ok
            }
            "ink" => self.ink_control(rest),
            "wheel" => {
                // Turn a plain mouse wheel by this many lines over the page.
                if let Some(tab) = self.w.tabs.get(self.w.active) {
                    let b = tab.web.bounds();
                    let at = tab.web.convertPoint_toView(NSPoint::new(b.size.width / 2.0, b.size.height / 2.0), None);
                    glide::wheel(&tab.web, 0.0, rest.parse().unwrap_or(0.0), at, NSEventModifierFlags::empty());
                }
                ok
            }
            "hit" => {
                // Which view would a real click at (x, y from top-left) reach?
                let mut it = rest.split(' ').filter_map(|v| v.parse::<f64>().ok());
                let (x, y) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
                let h = self.w.window.frame().size.height;
                let top = unsafe { self.w.root.superview() };
                let hit = top.and_then(|t| t.hitTest(NSPoint::new(x, h - y)));
                match hit {
                    Some(v) => {
                        let role = v.downcast_ref::<DimView>().map(|d| format!("{:?} {}", d.role(), d.arg())).unwrap_or_default();
                        format!(r#"{{"ok":true,"class":{},"role":{}}}"#, json(&v.class().name().to_string_lossy()), json(&role))
                    }
                    None => r#"{"ok":true,"class":null}"#.into(),
                }
            }
            "drag-sidebar" => {
                let x: f64 = rest.parse().unwrap_or(280.0);
                self.handle(Event::Drag(x - 40.0, false));
                self.handle(Event::Drag(x, true));
                ok
            }
            "probe-update" => {
                match &self.updater {
                    Some(u) => u.probe(),
                    None => {}
                }
                ok
            }
            "display-rate" => format!(r#"{{"ok":true,"value":{}}}"#, self.w.window.screen().map(|s| s.maximumFramesPerSecond()).unwrap_or(60)),
            "motion-probe" => {
                // Where things are on screen right now, as opposed to where
                // they are heading: [sidebar x, page x, page opacity].
                let on_screen = |v: &NSView| v.layer().and_then(|l| unsafe { l.presentationLayer() }).map(|p| (p.frame().origin.x, p.opacity() as f64));
                let side = on_screen(&self.w.sidebar).map(|p| p.0).unwrap_or(0.0);
                let web = self.w.tabs.get(self.w.active).and_then(|t| on_screen(&t.web)).unwrap_or((0.0, 1.0));
                format!(r#"{{"ok":true,"sidebar_x":{:.1},"page_x":{:.1},"page_opacity":{:.2}}}"#, side, web.0, web.1)
            }
            "tab" => {
                // tab move-space <tab index> <space> | tab move-window <tab index> <number|new>
                let mut parts = rest.split(' ');
                let (what, i, arg) = (parts.next().unwrap_or(""), parts.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0), parts.next().unwrap_or(""));
                match what {
                    "move-space" => self.move_tab_to_space(i, arg.parse().unwrap_or(0)),
                    "move-window" => self.move_tab_to_window(i, arg.parse::<isize>().ok()),
                    _ => {}
                }
                ok
            }
            "window" => {
                // window new | private | close | focus <number>
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, ""));
                match what {
                    "new" => self.open_window(None, false),
                    "private" => self.open_window(None, true),
                    "close" => self.w.window.close(),
                    "focus" => {
                        if let Ok(n) = arg.parse::<isize>() {
                            if self.focus(n) {
                                self.key = n;
                            }
                        }
                    }
                    _ => {}
                }
                ok
            }
            "settings" => {
                // settings open | close | set <tabs|sidebar|search|custom|block|updates> <value>
                let mut parts = rest.splitn(3, ' ');
                let (what, name, value) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                match what {
                    "open" => self.run(Command::OpenSettings),
                    "forget" => self.setting_changed(settings::FORGET + name.parse::<isize>().unwrap_or(0)),
                    "pane" => {
                        if let Some(ui) = &self.settings {
                            ui.show_pane(name.parse().unwrap_or(0));
                        }
                    }
                    "ext-toggle" => self.setting_changed(settings::EXT_TOGGLE + name.parse::<isize>().unwrap_or(0)),
                    "close" => {
                        if let Some(ui) = &self.settings {
                            ui.window.close();
                        }
                    }
                    "set" => {
                        let Some(ui) = &self.settings else {
                            let _ = reply.send(r#"{"ok":false,"error":"settings are not open"}"#.into());
                            return;
                        };
                        let state = if value == "on" { NSControlStateValueOn } else { NSControlStateValueOff };
                        let tag = match name {
                            "tabs" => {
                                ui.tabs.setSelectedSegment(if value == "sidebar" { 1 } else { 0 });
                                settings::TABS
                            }
                            "sidebar" => {
                                ui.sidebar.setState(state);
                                settings::SIDEBAR
                            }
                            "search" => {
                                ui.search.selectItemAtIndex(value.parse().unwrap_or(0));
                                settings::SEARCH
                            }
                            "custom" => {
                                ui.search.selectItemAtIndex(settings::ENGINES.len() as isize);
                                ui.custom.setStringValue(&ns(value));
                                settings::CUSTOM
                            }
                            "block" => {
                                ui.block.setState(state);
                                settings::BLOCK
                            }
                            "motion" => {
                                ui.motion.setState(state);
                                settings::MOTION
                            }
                            "updates" => {
                                ui.updates.setState(state);
                                settings::UPDATES
                            }
                            _ => 0,
                        };
                        self.setting_changed(tag);
                    }
                    _ => {}
                }
                ok
            }
            "downloads" => {
                // downloads toggle | downloads act <row> | downloads clear
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, "0"));
                match what {
                    "toggle" => self.toggle_downloads(),
                    "act" => self.download_action(arg.parse().unwrap_or(0)),
                    "clear" => self.click(Role::DownloadsClear, 0),
                    _ => {}
                }
                ok
            }
            "cancel-download" => {
                if let Some(key) = self.downloading.keys().next().copied() {
                    self.cancel_download(key);
                }
                ok
            }
            "title-double-click" => {
                self.handle(Event::TitleDoubleClick);
                ok
            }
            "peek" | "unpeek" => {
                if verb == "peek" {
                    self.hover(Role::SideEdge, 0, true);
                } else {
                    self.hover(Role::SidePeek, 0, false);
                }
                ok
            }
            "hover" | "unhover" => {
                if rest == "reload" {
                    self.hover(Role::Reload, 0, verb == "hover");
                    return drop(reply.send(ok));
                }
                let index: usize = rest.parse().unwrap_or(0);
                match self.w.tabs.get(index).map(|t| t.id) {
                    Some(id) => {
                        self.hover(Role::Tab, id, verb == "hover");
                        ok
                    }
                    None => r#"{"ok":false,"error":"no such tab"}"#.into(),
                }
            }
            "eval" => {
                let Some(tab) = self.w.tabs.get(self.w.active) else {
                    let _ = reply.send(r#"{"ok":false,"error":"no tab"}"#.into());
                    return;
                };
                let js = format!(
                    "(()=>{{try{{const v=({});return JSON.stringify(v===undefined?null:v)}}catch(e){{return JSON.stringify({{error:String(e)}})}}}})()",
                    rest
                );
                let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                    let text = unsafe { value.as_ref() }
                        .and_then(|v| v.downcast_ref::<NSString>())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "null".into());
                    let _ = reply.send(format!(r#"{{"ok":true,"value":{text}}}"#));
                });
                unsafe { tab.web.evaluateJavaScript_completionHandler(&ns(&js), Some(&block)) };
                return;
            }
            "quit" => {
                let _ = reply.send(ok);
                self.run(Command::Quit);
                return;
            }
            _ => r#"{"ok":false,"error":"unknown verb"}"#.into(),
        };
        let _ = reply.send(out);
    }

    fn state_json(&self) -> String {
        let tabs: Vec<String> = self
            .w
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let f = t.view.pill.frame();
                format!(
                    r#"{{"id":{},"title":{},"url":{},"active":{},"loading":{},"sleeping":{},"space":{},"folder":{},"shown":{},"blocked":{},"icon":{},"x":{},"y":{},"w":{},"close_visible":{}}}"#,
                    t.id,
                    json(&t.title),
                    json(&t.url),
                    i == self.w.active,
                    t.loading,
                    t.pending.is_some(),
                    t.space,
                    t.folder.map(|f| f.to_string()).unwrap_or_else(|| "null".into()),
                    !t.view.pill.isHidden(),
                    t.blocked,
                    self.icons.contains_key(&t.icon_url),
                    f.origin.x,
                    f.origin.y,
                    f.size.width,
                    !t.view.close.isHidden()
                )
            })
            .collect();
        let items: Vec<String> = self.w.palette.items.iter().map(|i| format!(r#"{{"title":{},"detail":{}}}"#, json(&i.title), json(&i.detail))).collect();
        let f = self.w.window.frame();
        // screencapture wants a top-left origin on the main display.
        let screen_h = NSScreen::screens(self.mtm).firstObject().map(|s| s.frame().size.height).unwrap_or(0.0);
        format!(
            r#"{{"ok":true,"engine":"webkit","tabs":[{}],"palette":{{"open":{},"find":{},"mode":"{:?}","text":{},"selected":{},"items":[{}]}},"status":{{"address":{},"info":{}}},"updater":{},"update":{},"extensions":{},"ext_items":{},"blocker":{{"on":{},"full_lists":{},"building":{}}},"dragging":{},"naming":{},"folders":{},"spaces":{{"active":{},"drop":{},"names":{},"chips":{},"list":{}}},"layout":{{"vertical":{},"sidebar":{},"floating":{},"content_x":{}}},"downloading":{},"downloads":{},"permissions":{},"app_menu":{},"settings":{{"open":{},"number":{},"pane":{},"panes":{},"extensions":{}}},"config":{},"ext_menu":{},"ext_panel":{{"open":{},"rows":{}}},"dl":{{"button":{},"open":{},"empty":{},"scroll":[{},{}],"rows":{}}},"windows":{{"count":{},"private":{},"numbers":{}}},"window":{{"title":{},"number":{},"bounds":{{"x":{},"y":{},"width":{},"height":{}}}}}}}"#,
            tabs.join(","),
            self.w.palette.open,
            json(&self.w.palette.count.stringValue().to_string()),
            self.w.palette.mode,
            json(&self.palette_text()),
            self.w.palette.selected,
            items.join(","),
            json(&self.w.address_text.stringValue().to_string()),
            json(&self.w.info.stringValue().to_string()),
            self.updater.is_some(),
            json(self.update.as_deref().unwrap_or("")),
            serde_json::to_string(&self.extensions.iter().map(|e| e.0.clone()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.ext_items).unwrap_or_else(|_| "[]".into()),
            self.config.block_trackers,
            self.full.len(),
            self.full_building,
            self.w.drag_ghost.is_some(),
            self.w.naming.as_ref().map_or("null".into(), |n| format!(r#"{{"id":{},"text":{},"focused":{}}}"#, n.0, json(&n.1.stringValue().to_string()), n.1.currentEditor().is_some())),
            serde_json::to_string(&self.w.folders).unwrap_or_else(|_| "[]".into()),
            self.w.space,
            self.w.drop_space.map(|d| d as i64).unwrap_or(-1),
            self.w.space_chips.first().map(|c| !c.name.isHidden()).unwrap_or(false),
            {
                // Centre of each space's chip in window coordinates (from the top-left).
                let centres: Vec<(f64, f64)> = self.w.space_chips.iter().map(|c| {
                    let f = c.chip.frame();
                    let p = self.w.root.convertPoint_fromView(NSPoint::new(f.origin.x + f.size.width / 2.0, f.origin.y + f.size.height / 2.0), Some(&self.w.spacebar));
                    (p.x.round(), p.y.round())
                }).collect();
                serde_json::to_string(&centres).unwrap_or_else(|_| "[]".into())
            },
            serde_json::to_string(&self.w.spaces).unwrap_or_else(|_| "[]".into()),
            self.config.vertical_tabs,
            !self.w.sidebar.isHidden(),
            !self.w.side_peek.isHidden(),
            self.w.content.frame().origin.x,
            serde_json::to_string(&self.downloading.values().map(|d| (d.name.clone(), d.progress())).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.downloads).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&perms::list()).unwrap_or_else(|_| "[]".into()),
            {
                // Titles in the app ("Dim") menu, with their shortcut key.
                let app = NSApplication::sharedApplication(self.mtm);
                let items = app.mainMenu().and_then(|m| m.itemAtIndex(0)).and_then(|i| i.submenu()).map(|m| m.itemArray().iter().filter(|i| !i.isSeparatorItem()).map(|i| format!("{}{}", i.title(), if i.keyEquivalent().length() > 0 { format!(" ⌘{}", i.keyEquivalent()) } else { String::new() })).collect::<Vec<_>>()).unwrap_or_default();
                serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
            },
            self.settings.as_ref().map(|ui| ui.window.isVisible()).unwrap_or(false),
            self.settings.as_ref().map(|ui| ui.window.windowNumber()).unwrap_or(0),
            self.settings.as_ref().map(|ui| ui.pane()).unwrap_or(0),
            serde_json::to_string(&settings::PANES.iter().map(|p| p.0).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.settings.as_ref().map(|ui| ui.extension_texts()).unwrap_or_default()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.config).unwrap_or_else(|_| "{}".into()),
            serde_json::to_string(&self.ext_menu.itemArray().iter().map(|i| i.title().to_string()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            self.w.ext_panel.popover.isShown(),
            serde_json::to_string(&*self.w.ext_panel.said.borrow()).unwrap_or_else(|_| "[]".into()),
            !self.w.dl.button.isHidden(),
            self.w.dl.popover.isShown(),
            json(&if self.w.dl.empty.isHidden() { String::new() } else { self.w.dl.empty.stringValue().to_string() }),
            self.w.dl.list.frame().size.height,
            self.w.dl.scroll.frame().size.height,
            serde_json::to_string(&self.w.dl.shown.iter().enumerate().map(|(i, r)| {
                let kind = match r { DownloadRow::Active(_) => "active", DownloadRow::Stopped(_) => "stopped", DownloadRow::Done(_) => "done" };
                let v = &self.w.dl.rows[i];
                (kind.to_string(), v.name.stringValue().to_string(), v.detail.stringValue().to_string())
            }).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            1 + self.others.len(),
            self.w.private,
            serde_json::to_string(&std::iter::once(&self.w).chain(self.others.iter()).map(|w| w.id).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            json(self.w.tabs.get(self.w.active).map(|t| t.title.as_str()).unwrap_or("")),
            self.w.window.windowNumber(),
            f.origin.x as i64,
            (screen_h - f.origin.y - f.size.height) as i64,
            f.size.width as i64,
            f.size.height as i64
        )
    }
}
