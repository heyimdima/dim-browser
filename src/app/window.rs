//! Opening, building and closing windows, and finding the right one for an event.

use super::*;
use std::path::{Path, PathBuf};

/// WebKit files cookies and extension data under the app, not under Dim's
/// data folder. A profile with its own folder (DIM_DATA_DIR) gets its own of
/// those too, so it can never touch the user's.
pub(super) fn own_profile() -> Option<Retained<NSUUID>> {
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

pub(super) fn data_store(mtm: MainThreadMarker) -> Retained<WKWebsiteDataStore> {
    match own_profile() {
        Some(id) => unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&id, mtm) },
        None => unsafe { WKWebsiteDataStore::defaultDataStore(mtm) },
    }
}

/// Where a throwaway profile keeps site data: gone when Dim quits.
pub(super) fn memory_store(mtm: MainThreadMarker) -> Retained<WKWebsiteDataStore> {
    thread_local! {
        static STORE: std::cell::OnceCell<Retained<WKWebsiteDataStore>> = const { std::cell::OnceCell::new() };
    }
    STORE.with(|s| s.get_or_init(|| unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) }).clone())
}

/// Let pages draw as often as the display does. WebKit otherwise keeps them
/// near 60 frames a second, also on a 120 Hz display. The setting is not
/// public: without it, pages stay at 60.
pub(super) fn full_frame_rate(prefs: &objc2_web_kit::WKPreferences) {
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

pub(super) fn extension_controller(mtm: MainThreadMarker) -> Retained<WKWebExtensionController> {
    unsafe {
        let config = if std::env::var_os("DIM_EPHEMERAL").is_some() {
            let config = WKWebExtensionControllerConfiguration::nonPersistentConfiguration(mtm);
            config.setDefaultWebsiteDataStore(Some(&memory_store(mtm)));
            config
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

/// Safari's version, so sites that sniff the user agent see a current Safari.
pub(super) fn safari_version() -> String {
    NSBundle::bundleWithPath(ns_string!("/Applications/Safari.app"))
        .and_then(|b| b.objectForInfoDictionaryKey(ns_string!("CFBundleShortVersionString")))
        .and_then(|v| v.downcast::<NSString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "18.0".into())
}

/// A window that was closed and can come back.
pub(super) struct ClosedWindow {
    /// Where its files are: in place, if it returns with the next window or
    /// launch, or in the `closed` folder.
    dir: PathBuf,
    /// When, in the same count as closed tabs.
    order: u64,
}

/// Closed windows with spaces or folders that are kept at the most.
const MAX_CLOSED: usize = 20;

/// Move a window's files. The first window's lie in the data folder itself,
/// among other things, so this goes file by file. What makes it a window
/// goes last: if Dim is stopped halfway, nothing is lost.
fn move_window(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let pictures: Vec<_> = std::fs::read_dir(from.join("ink")).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
    if !pictures.is_empty() {
        std::fs::create_dir_all(to.join("ink"))?;
    }
    for name in pictures {
        std::fs::rename(from.join("ink").join(&name), to.join("ink").join(&name))?;
    }
    for name in ["spaces.json", "session.json"] {
        if from.join(name).exists() {
            std::fs::rename(from.join(name), to.join(name))?;
        }
    }
    let _ = std::fs::remove_dir(from.join("ink"));
    let _ = std::fs::remove_dir(from);
    Ok(())
}

/// Folders in `dir`, in the order of the numbers they are named by.
fn numbered(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(u64, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e.path()))).filter(|d| d.1.is_dir()).collect();
    found.sort();
    found.into_iter().map(|d| d.1).collect()
}

/// The windows to open at launch besides the first, whose files are in
/// `data`. If that one has nothing in it, another takes its place, so that
/// no empty window opens next to the ones wanted.
fn saved_windows(data: &Path) -> Vec<PathBuf> {
    let mut saved = numbered(&data.join("windows"));
    saved.retain(|dir| {
        let wanted = Kept::is_in(dir) && !Kept::load(dir).blank();
        // One that was damaged is left where it is, for its `.bad` files.
        if !wanted && !damaged(dir) {
            let _ = std::fs::remove_dir_all(dir);
        }
        wanted
    });
    if !saved.is_empty() && Kept::load(data).blank() && !damaged(data) && move_window(&saved[0], data).is_ok() {
        saved.remove(0);
    }
    saved
}

fn damaged(dir: &Path) -> bool {
    ["session.json", "spaces.json"].iter().any(|name| store::has_bad(&dir.join(name)))
}

/// Delete ink pictures that no space refers to any more: `folders` are all
/// the places windows are kept in. Only what is certainly Dim's, a day old
/// (`before`), and not if any space may have gone unread.
fn sweep_ink(folders: &[PathBuf], before: SystemTime) {
    if folders.iter().any(|dir| damaged(dir)) {
        return;
    }
    let used: std::collections::HashSet<u64> = folders.iter().flat_map(|dir| Kept::load(dir).spaces).filter_map(|s| s.ink.map(|i| i.id())).collect();
    for entry in folders.iter().filter_map(|dir| std::fs::read_dir(dir.join("ink")).ok()).flatten().flatten() {
        let path = entry.path();
        let picture = path.extension().is_some_and(|e| e == "jpg" || e == "png");
        let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| u64::from_str_radix(s, 16).ok());
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < before);
        if picture && old && id.is_some_and(|id| !used.contains(&id)) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The back of the sidebar when it floats over the page.
struct Peek {
    view: Retained<DimView>,
    shape: Retained<DimView>,
    fx: Retained<NSView>,
    tint: Retained<NSView>,
    mask: Retained<objc2_quartz_core::CAShapeLayer>,
    line: Retained<objc2_quartz_core::CAShapeLayer>,
}

fn build_peek(mtm: MainThreadMarker) -> Peek {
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
    Peek { view: side_peek, shape: peek_shape, fx: Retained::into_super(peek_fx), tint: peek_tint, mask: peek_mask, line: peek_line }
}

/// Would enough of the top of a window at `f` be on a screen to drag it by?
fn in_reach(f: NSRect, screen: NSRect) -> bool {
    let (left, right) = (f.origin.x.max(screen.origin.x), (f.origin.x + f.size.width).min(screen.origin.x + screen.size.width));
    let top = f.origin.y + f.size.height;
    right - left >= 200.0 && top - 32.0 >= screen.origin.y && top <= screen.origin.y + screen.size.height
}

/// Build one browser window and its chrome (no tabs yet).
pub(super) fn build_win(mtm: MainThreadMarker, handler_ref: &Retained<Handler>, bounds: Option<[i32; 4]>, dir: Option<std::path::PathBuf>, private: bool) -> Win {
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
    // macOS makes every window on the main screen; one that was on another
    // goes back there, if that screen is still connected.
    if NSScreen::screens(mtm).iter().any(|s| in_reach(frame, s.frame())) {
        window.setFrame_display(frame, false);
    }
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitle(ns_string!("Dim"));
    // (Low enough for any panel to fit between the bars.)
    window.setMinSize(NSSize::new(480.0, 360.0));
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

    let card = || {
        let card = NSView::new(mtm);
        set_bg(&card, &rgb(BG, 1.0));
        set_radius(&card, PAGE_RADIUS);
        // Clips the page to the corners; the hairline draws on top of it.
        if let Some(layer) = card.layer() {
            layer.setMasksToBounds(true);
        }
        set_border(&card, &white(0.08), 1.0);
        root.addSubview(&card);
        card
    };
    let drop_place = DropPlace::new(mtm, &root);
    let (content, aside) = (card(), card());
    aside.setHidden(true);
    let split_resize = DimView::new(mtm, Role::SplitResize, 0);
    split_resize.setHidden(true);
    root.addSubview(&split_resize);
    let progress = NSView::new(mtm);
    set_bg(&progress, &rgb(ACCENT, 1.0));
    progress.setHidden(true);
    root.addSubview(&progress);
    // The sidebar sits above the page so it can float over it when hidden.
    let side_edge = DimView::new(mtm, Role::SideEdge, 0);
    side_edge.setHidden(true);
    root.addSubview(&side_edge);
    let peek = build_peek(mtm);
    root.addSubview(&peek.view);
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

    let glass: Vec<Retained<NSView>> = vec![Retained::into_super(fx), tint.clone(), peek.fx, peek.tint];
    let ink = InkUi::new(mtm, &root, &tint, &peek.shape, glass);

    let drawer = Drawer::new(mtm, &root);
    let palette = build_palette(mtm, &root, &handler);
    palette.fx.addSubview_positioned_relativeTo(&ink.card.view, NSWindowOrderingMode::Below, Some(&palette.glass));
    let dl = build_downloads(mtm, &status);
    let ext_panel = ExtPanel::new(mtm);
    let space_panel = SpacePanel::new(mtm);
    let ext_all = icon_button(mtm, Role::Extensions, "puzzlepiece.extension", 12.0, &rgb(MUTED, 1.0));
    ext_all.0.setToolTip(Some(ns_string!("Extensions")));
    status.addSubview(&ext_all.0);

    Win {
        id: window.windowNumber(),
        dir,
        private,
        store: Default::default(),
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
        peek_shape: peek.shape,
        peek_mask: peek.mask,
        peek_line: peek.line,
        folder_add,
        folder_add_icon,
        folder_add_text,
        folder_rule,
        spacebar,
        space_add,
        space_add_icon,
        side_edge,
        side_peek: peek.view,
        side_resize,
        ext_all,
        ext_panel,
        space_panel,
        drawer,
        dl,
        content,
        aside,
        split_resize,
        splits: Vec::new(),
        paired: None,
        drop_side: None,
        before: None,
        pressed_from: None,
        lifted: None,
        area: rect(0.0, 0.0, 0.0, 0.0),
        under: None,
        deep: Vec::new(),
        awaited: None,
        unseen: false,
        awake: Vec::new(),
        drop_place,
        drop_at: None,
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
        held: None,
        ink,
        light: false,
        clear: [false; 2],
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
        unsaved: false,
        gone: false,
        stopped: Vec::new(),
        downloads: Vec::new(),
        notice: String::new(),
        notice_seq: 0,
        side_shown: false,
        side_leaves: None,
        changed: None,
        leaving: Vec::new(),
        way_back: None,
        fades: None,
    }
}

/// Addresses on the command line. `-Key value` pairs are macOS defaults
/// overrides (e.g. -SUEnableAutomaticChecks NO), not addresses.
pub fn addresses() -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg.starts_with("--") {
            continue;
        }
        if arg.starts_with('-') {
            args.next();
            continue;
        }
        found.push(arg);
    }
    found
}

/// A panic is also written to the data folder: an app opened from the Finder
/// has nowhere else to show it.
fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let trace = std::backtrace::Backtrace::force_capture();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(store::data_dir().join("panic.log")) {
            let _ = writeln!(f, "Dim {} panic: {info}\n{trace}\n", env!("CARGO_PKG_VERSION"));
        }
        previous(info);
    }));
}

/// See the mouse's events before AppKit hands them out.
fn watch_mouse(mtm: MainThreadMarker) {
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
    let swipe = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        if wheel_event(ev, ev.window(mtm).as_deref()) { std::ptr::null_mut() } else { event.as_ptr() }
    });
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::ScrollWheel, &swipe) });
    // Lives as long as the app.
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &monitor) });
    let drawers = RcBlock::new(|event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        if drawer::watch(unsafe { event.as_ref() }) { std::ptr::null_mut() } else { event.as_ptr() }
    });
    let mask = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown | NSEventMask::KeyDown;
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &drawers) });
    // A pressed tab or slider is followed here rather than by its own view:
    // that stops hearing about the pointer once it is over another window
    // (the drag preview included) or, for the slider, just off its line.
    let follow = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        let done = ev.r#type() == NSEventType::LeftMouseUp;
        // Where it is in the given window of ours. The event may be addressed
        // to another one (or to none): go through screen coordinates.
        let within = |window: &NSWindow| match ev.window(mtm) {
            Some(w) if w.windowNumber() == window.windowNumber() => ev.locationInWindow(),
            Some(w) => window.convertPointFromScreen(w.convertPointToScreen(ev.locationInWindow())),
            None => window.convertPointFromScreen(ev.locationInWindow()),
        };
        if let Some((number, id)) = crate::views::TAB_PRESS.get() {
            if done {
                crate::views::TAB_PRESS.set(None);
            }
            if let Some(window) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number) {
                let p = within(&window);
                dispatch_to(Some(number), Event::TabDrag { id, x: p.x, y: p.y, done });
            }
        }
        if let Some(slider) = crate::views::SLIDING.with_borrow(|s| s.clone()) {
            if done {
                crate::views::SLIDING.set(None);
            }
            if let Some(window) = slider.window() {
                slider.slide(within(&window), done);
            }
        }
        event.as_ptr()
    });
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp, &follow) });
}

pub fn start(mtm: MainThreadMarker, app: &NSApplication, t0: Instant) {
    log_panics();
    let debug = std::env::var_os("DIM_DEBUG").is_some();
    let mark = |what: &str| {
        if debug {
            eprintln!("dim: {:>4} ms  {what}", t0.elapsed().as_millis());
        }
    };
    mark("start");
    let data_dir = store::data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    crate::instance::claim(mtm, &data_dir);
    perms::load(&data_dir);
    let mut config = Config::load(&data_dir);
    // 220 was the old default width; this build's default is wider.
    if config.sidebar_width == 220 {
        config.sidebar_width = SIDEBAR_W;
    }
    omnibox::set_search_url(&config.search_url);
    let saved = saved_windows(&data_dir);
    let handler = Handler::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*handler)));
    let ext_menu = menu::install(mtm, app, &handler);

    let first = build_win(mtm, &handler, Kept::load(&data_dir).bounds, Some(data_dir.clone()), false);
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
        own_rules: None,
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
        lists_complete: false,
        lists_failed: 0,
        lists_timer: None,
        downloading: HashMap::new(),
        stopped: Vec::new(),
        download_ticking: false,
        downloads: Vec::new(),
        save_due: false,
        closed_windows: Vec::new(),
        closed_count: 0,
        quitting: false,
        private_used: false,
        quit_answer: true,
        over: false,
        may_quit: false,
        context_menu: None,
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
    app_state.load_downloads();
    app_state.load_rules();
    // Tests leave the updater off unless they ask for it.
    if !app_state.test || std::env::var_os("DIM_TEST_UPDATER").is_some() {
        let automatic = app_state.config.check_for_updates && std::env::var_os("DIM_NO_UPDATE_CHECK").is_none();
        app_state.updater = updater::start(&app_state.handler, automatic);
    }
    app_state.load_extensions();
    crate::native::watch();
    ink_ui::watch_sight();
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
    app_state.restore_session(&addresses());
    mark("tabs created");
    // Any other windows that were open last time.
    let first = app_state.key;
    for dir in saved {
        app_state.open_window(Some(dir), false);
    }
    app_state.focus(first);
    if !app_state.others.is_empty() {
        app_state.w.window.makeKeyAndOrderFront(None);
    }
    app_state.prune_icons();
    app_state.find_closed();
    let bad = store::take_set_aside();
    if !bad.is_empty() {
        app_state.set_notice(&format!("a file could not be read; kept as {}", bad.join(", ")));
    }
    // Not while the first page is loading.
    crate::ink::warm(std::time::Duration::from_secs(2));
    watch_mouse(mtm);
    APP.with(|a| *a.borrow_mut() = Some(app_state));
    control::serve();
}

/// Dim is about to end. (Inside a handler, say while it shows a dialog, the
/// state cannot be reached; it was saved a second after the last change.)
pub fn shutdown() {
    with_app(|app| {
        app.close_ink();
        app.finish_inks();
        app.save_all();
        app.over = true;
    });
    store::finish();
    control::remove_socket();
}

/// Ask macOS to quit Dim, once the current event is over: `should_quit` has
/// the last word. By way of the run loop and not the main queue, which would
/// stand still for as long as quitting takes.
pub(super) fn request_quit(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let none: Option<&AnyObject> = None;
    let _: () = unsafe { msg_send![&*app, performSelector: sel!(terminate:), withObject: none, afterDelay: 0.0f64] };
}

/// Run `f` in a while, also when a dialog is up or Dim waits to quit. Unlike
/// a block on the main queue, it may itself start something that waits.
pub(super) fn after(seconds: f64, f: impl Fn() + 'static) {
    let block = RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| f());
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(seconds, false, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSModalPanelRunLoopMode);
    }
}

/// Whether macOS quits Dim to log out, restart or shut down.
fn logging_out() -> bool {
    let four = |s: &[u8; 4]| u32::from_be_bytes(*s);
    // The quit event says why, when it is one of these.
    let why: Option<Retained<NSAppleEventDescriptor>> = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent().and_then(|e| unsafe { msg_send![&*e, attributeDescriptorForKeyword: four(b"why?")] });
    why.is_some_and(|w| w.enumCodeValue() != 0 || w.typeCodeValue() != 0)
}

/// Dim was asked to quit: by the user, by macOS or for an update. Running
/// downloads would be lost, so ask first, and then stop them in a way that
/// lets them go on next time.
pub fn should_quit(mtm: MainThreadMarker) -> NSApplicationTerminateReply {
    // (Not when the Mac shuts down: that would be off, and nobody there.)
    if !logging_out() && with_app(|app| app.ask_first(Leaving::Quit)) == Some(true) {
        return NSApplicationTerminateReply::TerminateCancel;
    }
    let running = with_app(|app| app.running_count()).unwrap_or(0);
    if running == 0 {
        return NSApplicationTerminateReply::TerminateNow;
    }
    // Nobody is there to answer when the Mac shuts down.
    if !logging_out() && !quit_anyway(mtm, running) {
        return NSApplicationTerminateReply::TerminateCancel;
    }
    if with_app(|app| app.pause_all()) != Some(true) {
        return NSApplicationTerminateReply::TerminateNow;
    }
    // WebKit answers in a moment. If not, quit all the same.
    after(3.0, || dispatch(Event::Paused));
    NSApplicationTerminateReply::TerminateLater
}

/// Not asked from inside a handler: downloads go on while the user thinks.
fn quit_anyway(mtm: MainThreadMarker, running: usize) -> bool {
    if let Some(Some(answer)) = with_app(|app| app.test.then_some(app.quit_answer)) {
        return answer;
    }
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(&if running == 1 { "A download is still running".to_string() } else { format!("{running} downloads are still running") }));
    alert.setInformativeText(ns_string!("If you quit now, you can resume from Downloads when you open Dim again."));
    alert.addButtonWithTitle(ns_string!("Keep Downloading"));
    alert.addButtonWithTitle(ns_string!("Quit Anyway"));
    alert.runModal() == NSAlertSecondButtonReturn
}

/// May the user close this window? Closing the last one quits Dim, and it
/// must still be there if they would rather keep downloading.
pub fn should_close(mtm: MainThreadMarker, window: isize) -> bool {
    let wait = with_app(|app| app.others.is_empty() && app.running_count() > 0).unwrap_or(false);
    if wait {
        request_quit(mtm);
        return false;
    }
    with_app(|app| app.ask_first(Leaving::Window(window))) != Some(true)
}

impl App {
    /// Fill the current window from its saved session (or a start page).
    /// Only the active tab loads now; `cli` are addresses to open as well.
    pub(super) fn restore_session(&mut self, cli: &[String]) {
        let kept = self.w.dir.as_deref().map(Kept::load).unwrap_or_default();
        self.w.spaces = kept.spaces.clone();
        if self.w.spaces.is_empty() {
            self.w.spaces.push(SpaceDef::home());
        }
        self.w.space = kept.space;
        self.rebuild_space_chips();
        let shown = kept.first_shown();
        for saved in kept.tabs {
            let t = self.add_tab(None, Some((saved.url, saved.title)), true);
            let tab = &mut self.w.tabs[t];
            (tab.space, tab.folder, tab.home, tab.home_title) = (saved.space, saved.folder, saved.home, saved.home_title);
            if !saved.icon.is_empty() {
                self.load_saved_icon(&saved.icon);
                self.w.tabs[t].icon_url = saved.icon;
            }
            if let (Some(share), Some(before)) = (saved.beside, t.checked_sub(1)) {
                self.w.splits.push(Split { left: self.w.tabs[before].id, right: self.w.tabs[t].id, share });
            }
        }
        self.w.folders = kept.folders;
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
            match shown {
                Some(i) => self.activate(i),
                None => {
                    // The space on show had only a blank tab.
                    let i = self.insert_tab(None);
                    self.activate(i);
                    self.show_start_page();
                }
            }
        }
        self.layout();
    }

    /// Make the window with this number the current one. False if it is
    /// not one of ours (a popover or the Settings window, say).
    pub(super) fn focus(&mut self, id: isize) -> bool {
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
    pub(super) fn each_win(&mut self, mut f: impl FnMut(&mut App)) {
        f(self);
        for i in 0..self.others.len() {
            std::mem::swap(&mut self.w, &mut self.others[i]);
            f(self);
            std::mem::swap(&mut self.w, &mut self.others[i]);
        }
    }

    /// Switch to the window that holds a tab matching `found`.
    pub(super) fn locate(&mut self, found: impl Fn(&Tab) -> bool) -> bool {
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
    pub(super) fn route(&mut self, window: Option<isize>, ev: Event) {
        let web = |ptr: usize| move |t: &Tab| t.holds(ptr);
        let tab = |id: u32| move |t: &Tab| t.id == id;
        let placed = match &ev {
            Event::Finished(p) | Event::Crashed(p) | Event::Stayed(p) | Event::Closed(p) | Event::Touched(p) | Event::LeftEmpty(p) | Event::Emptied(p) | Event::Blocked(p) | Event::Drawn(p) | Event::NotDrawn(p) => self.locate(web(*p)),
            Event::NavStarted(p, _) | Event::NavCommitted(p, _) | Event::PopupBlocked(p, _) => self.locate(web(*p)),
            Event::Internal { web: p, .. } | Event::Failed { web: p, .. } | Event::OpenFrom { web: p, .. } => self.locate(web(*p)),
            Event::Web(id) | Event::IconUrl(id, _) | Event::ExtLoad(id, _) | Event::ExtActivate(id) | Event::ExtClose(id) => self.locate(tab(*id)),
            Event::TabDrag { id, .. } => self.locate(tab(*id)),
            Event::ClearNotice(seq) => {
                let seq = *seq;
                if self.w.notice_seq != seq
                    && let Some(i) = self.others.iter().position(|w| w.notice_seq == seq) {
                        std::mem::swap(&mut self.w, &mut self.others[i]);
                    }
                true
            }
            _ => window.map(|n| self.focus(n)).unwrap_or(false),
        };
        // About a window that is gone by now, or was never one of ours.
        if !placed && window.is_some() && matches!(ev, Event::SpaceMenu { .. } | Event::WindowClosing | Event::Focused | Event::Layout | Event::PaletteGone | Event::PageGone(_) | Event::Faded(_) | Event::PageReady(_) | Event::Poured) {
            return;
        }
        if !placed {
            // Not tied to a window of ours: it goes where the user is.
            let key = self.key;
            self.focus(key);
        }
        self.handle(ev);
    }

    /// Tell extensions about the current window.
    pub(super) fn announce_window(&mut self) {
        ext::add_window(&self.w.ext_win);
        unsafe {
            self.ext_controller.didOpenWindow(&ExtWindow::proto(&self.w.ext_win));
            self.ext_controller.didFocusWindow(Some(&ExtWindow::proto(&self.w.ext_win)));
        }
    }

    /// Every folder that holds a window: open, put away or closed.
    fn window_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.data_dir.clone()];
        dirs.extend(numbered(&self.data_dir.join("windows")));
        dirs.extend(numbered(&self.data_dir.join("closed")));
        dirs
    }

    fn windows(&self) -> impl Iterator<Item = &Win> {
        std::iter::once(&self.w).chain(&self.others).filter(|w| !w.gone)
    }

    /// Where the next new window is saved: the data folder if no window has
    /// it, else the first free number under `windows`.
    fn free_dir(&self) -> PathBuf {
        let free = |d: &PathBuf| !self.windows().any(|w| w.dir.as_ref() == Some(d));
        let base = self.data_dir.join("windows");
        Some(self.data_dir.clone()).filter(|d| free(d) && !Kept::is_in(d)).or_else(|| (1..).map(|n| base.join(n.to_string())).find(|d| free(d) && !d.exists())).unwrap_or(base)
    }

    /// File → New Window. One that was put away with its spaces comes back
    /// first, the profile's own before others.
    pub(super) fn new_window(&mut self, private: bool) {
        let closed = self.data_dir.join("closed");
        let away = |c: &ClosedWindow| !c.dir.starts_with(&closed);
        let own = self.closed_windows.iter().position(|c| c.dir == self.data_dir);
        match own.or_else(|| self.closed_windows.iter().rposition(away)).filter(|_| !private) {
            Some(i) => self.reopen_window(i),
            None => self.open_window(None, private),
        }
    }

    fn reopen_window(&mut self, i: usize) {
        let mut dir = self.closed_windows.remove(i).dir;
        if dir.starts_with(self.data_dir.join("closed")) {
            let to = self.free_dir();
            if let Err(e) = move_window(&dir, &to) {
                eprintln!("dim: could not reopen a window: {e}");
                return self.set_notice("that window could not be reopened");
            }
            dir = to;
        }
        self.open_window(Some(dir), false);
        self.key = self.w.id;
    }

    /// Remember the address of a tab that closed.
    pub(super) fn note_closed(&mut self, url: String) {
        self.closed_count += 1;
        self.w.closed.push((self.closed_count, url));
        if self.w.closed.len() > 100 {
            self.w.closed.remove(0);
        }
    }

    /// Bring back what was closed last: a tab of this window, or a window.
    pub(super) fn reopen_closed(&mut self) {
        let tab = self.w.closed.last().map_or(0, |c| c.0);
        // (`max_by_key` takes the last of equals, which is the newest.)
        let window = self.closed_windows.iter().enumerate().max_by_key(|(_, c)| c.order).map(|(i, c)| (i, c.order));
        match window {
            Some((i, order)) if tab == 0 || order > tab => self.reopen_window(i),
            _ => {
                if let Some((_, url)) = self.w.closed.pop() {
                    self.add_tab(Some(&url), None, false);
                    self.layout();
                    self.save_session();
                }
            }
        }
    }

    /// Forget closed tabs, and closed windows that were only tabs: they say
    /// where the user has been.
    pub(super) fn forget_closed(&mut self) {
        self.each_win(|a| a.w.closed.clear());
        let closed = self.data_dir.join("closed");
        store::finish();
        self.closed_windows.retain(|c| {
            let keep = !c.dir.starts_with(&closed) || Kept::load(&c.dir).lasting();
            if !keep {
                let _ = std::fs::remove_dir_all(&c.dir);
            }
            keep
        });
    }

    /// At launch: closed windows with spaces or folders can still be
    /// reopened. Ones that were only tabs go, and so do pictures that belong
    /// to no space.
    fn find_closed(&mut self) {
        let mut lasting = 0;
        for dir in numbered(&self.data_dir.join("closed")).into_iter().rev() {
            if damaged(&dir) {
                continue;
            }
            if lasting < MAX_CLOSED && Kept::load(&dir).lasting() {
                lasting += 1;
                self.closed_windows.insert(0, ClosedWindow { dir, order: 0 });
            } else {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        let (dirs, day) = (self.window_dirs(), std::time::Duration::from_secs(24 * 3600));
        std::thread::spawn(move || sweep_ink(&dirs, SystemTime::now() - day));
    }

    /// Open another window and make it current. `dir` restores a saved one;
    /// otherwise it starts with a fresh tab.
    pub(super) fn open_window(&mut self, dir: Option<PathBuf>, private: bool) {
        let restoring = dir.is_some();
        let dir = if private { None } else { Some(dir.unwrap_or_else(|| self.free_dir())) };
        self.private_used |= private;
        // Offset from the window the user is in, so both stay visible.
        let f = self.w.window.frame();
        let bounds = if restoring { dir.as_deref().and_then(|d| Kept::load(d).bounds) } else { Some([f.origin.x as i32 + 28, f.origin.y as i32 - 28, f.size.width as i32, f.size.height as i32]) };
        let win = build_win(self.mtm, &self.handler, bounds, dir, private);
        let old = std::mem::replace(&mut self.w, win);
        // (All windows were closed, but something kept Dim open.)
        if !old.gone {
            self.others.push(old);
        }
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

    /// The current window is closing: save it, let go of its tabs and move
    /// on to another.
    pub(super) fn window_closing(&mut self) {
        // As Dim quits, macOS closes every window after all is saved. That
        // is not the user closing them: they come back at the next launch.
        if self.w.gone || self.over {
            return;
        }
        self.close_drawer();
        if self.painting_here() {
            self.close_ink();
        }
        self.finish_inks();
        self.save_window();
        let kept = self.kept();
        while !self.w.tabs.is_empty() {
            let mut tab = self.w.tabs.remove(0);
            unsafe { self.ext_controller.didCloseTab_windowIsClosing(&ExtTab::proto(&tab.ext), true) };
            tab.drop_web(&self.handler, false);
        }
        if self.w.private {
            perms::forget_window(self.w.id);
            self.forget_private_icons();
        }
        unsafe { self.ext_controller.didCloseWindow(&ExtWindow::proto(&self.w.ext_win)) };
        ext::remove_window(&self.w.ext_win);
        self.w.gone = true;
        // Nobody can resume these any more.
        for old in std::mem::take(&mut self.w.stopped) {
            self.remove_partial(&old.path);
        }
        let away = self.w.dir.clone().is_some_and(|dir| self.put_away(dir, &kept));
        match self.others.pop() {
            Some(next) => {
                self.w = next;
                self.key = self.w.id;
                if away {
                    self.set_notice("window closed · ⇧⌘T brings its spaces back");
                }
            }
            // The last one: Dim quits, unless Settings is still open.
            None => {
                if let Some(ui) = &self.settings {
                    ui.window.close();
                }
            }
        }
    }

    /// Decide what becomes of a closed window's files. As the last ordinary
    /// window it stays as it is, like when quitting. (Private windows do not
    /// count: they keep nothing.) Closed next to another, it is meant to go:
    /// it moves aside, where it can be reopened. But the profile's own
    /// spaces and folders stay put, for the next window or launch. True if
    /// spaces or folders went with it.
    fn put_away(&mut self, dir: PathBuf, kept: &Kept) -> bool {
        store::finish();
        let (own, last) = (dir == self.data_dir, !self.windows().any(|w| w.dir.is_some()));
        if kept.blank() {
            if own {
                for name in ["session.json", "spaces.json"].iter().filter(|_| !last) {
                    let _ = std::fs::remove_file(dir.join(name));
                }
            } else {
                let _ = std::fs::remove_dir_all(dir);
            }
            return false;
        }
        let mut at = dir;
        if !last && !(own && kept.lasting()) {
            let closed = self.data_dir.join("closed");
            let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            let to = (millis..).map(|n| closed.join(n.to_string())).find(|d| !d.exists()).unwrap_or(closed);
            // If it cannot move it stays, and opens at the next launch.
            match move_window(&at, &to) {
                Ok(()) => at = to,
                Err(e) => eprintln!("dim: a closed window stays where it is: {e}"),
            }
        }
        self.closed_count += 1;
        self.closed_windows.push(ClosedWindow { dir: at, order: self.closed_count });
        kept.lasting()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABS: &str = r#"{"urls":["https://a.test/"],"titles":["A"],"active":0}"#;
    const WORK: &str = r#"{"spaces":[{"name":"Work","color":1,"ink":{"id":171,"day":false,"grain":0.4,"texture":0}}]}"#;

    /// A data folder with these files; pictures are empty.
    fn profile(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dim-window-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (path, text) in files {
            std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.join(path), text).unwrap();
        }
        dir
    }

    #[test]
    fn a_window_only_goes_back_to_a_screen_that_is_there() {
        let (main, left) = (rect(0.0, 0.0, 1920.0, 1080.0), rect(-1728.0, -37.0, 1728.0, 1117.0));
        let was = rect(-1500.0, 120.0, 1280.0, 800.0);
        assert!(in_reach(was, left));
        assert!(!in_reach(was, main));
        // Its title bar above the screen, or below it.
        assert!(!in_reach(rect(100.0, 400.0, 1280.0, 800.0), main));
        assert!(!in_reach(rect(100.0, -790.0, 1280.0, 800.0), main));
        assert!(in_reach(rect(100.0, -600.0, 1280.0, 800.0), main));
    }

    #[test]
    fn another_window_takes_an_empty_first_ones_place() {
        let dir = profile("promote", &[("windows/10/session.json", TABS), ("windows/2/session.json", TABS), ("windows/2/spaces.json", WORK), ("windows/2/ink/ab.jpg", ""), ("windows/3/session.json", "{}"), ("config.json", "{}")]);
        assert_eq!(saved_windows(&dir), [dir.join("windows/10")]);
        assert!(dir.join("ink/ab.jpg").exists() && !dir.join("windows/2").exists() && !dir.join("windows/3").exists());
        assert_eq!(Kept::load(&dir).spaces[0].name, "Work");
        // With something of its own it stays the first.
        assert_eq!(saved_windows(&dir), [dir.join("windows/10")]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_first_window_is_not_replaced() {
        let dir = profile("damaged", &[("spaces.json", "{"), ("windows/1/session.json", TABS), ("windows/2/spaces.json", "[")]);
        assert_eq!(saved_windows(&dir), [dir.join("windows/1")]);
        assert!(dir.join("spaces.json.bad").exists() && dir.join("windows/2/spaces.json.bad").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_pictures_no_space_has_are_swept() {
        let files = [("spaces.json", WORK), ("ink/ab.jpg", ""), ("ink/ab.png", ""), ("ink/cd.jpg", ""), ("ink/notes.txt", ""), ("ink/holiday.jpg", ""), ("windows/1/spaces.json", "{}"), ("windows/1/ink/ab.jpg", ""), ("windows/1/ink/ef.png", "")];
        let dir = profile("sweep", &files);
        let folders = [dir.clone(), dir.join("windows/1")];
        let left = || files.iter().filter(|f| f.0.contains("ink/") && dir.join(f.0).exists()).map(|f| f.0).collect::<Vec<_>>();
        // Too new to be sure about.
        sweep_ink(&folders, SystemTime::now() - std::time::Duration::from_secs(60));
        assert_eq!(left().len(), 7);
        let soon = SystemTime::now() + std::time::Duration::from_secs(60);
        // A space that could not be read may have wanted them.
        std::fs::write(dir.join("windows/1/spaces.json.bad"), "{").unwrap();
        sweep_ink(&folders, soon);
        assert_eq!(left().len(), 7);
        std::fs::remove_file(dir.join("windows/1/spaces.json.bad")).unwrap();
        sweep_ink(&folders, soon);
        assert_eq!(left(), ["ink/ab.jpg", "ink/ab.png", "ink/notes.txt", "ink/holiday.jpg", "windows/1/ink/ab.jpg"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
