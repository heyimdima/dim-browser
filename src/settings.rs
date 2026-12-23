//! The Settings window (⌘,): a list of panes over `config.json`.
//!
//!   General · Search · Privacy · Extensions · Advanced
//!
//! A pane is groups of rows: what it is on the left, its control on the
//! right.
//!
//! Every control sends `settingChanged:` with its tag; the app reads the
//! control, updates the config and applies it at once. There is no Save
//! button.

use crate::handler::Handler;
use crate::store::Config;
use crate::views::{DimView, Role, font, label, rect, rgb, set_bg, set_radius, symbol, white};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, Message, sel};
use objc2_app_kit::*;
use objc2_foundation::*;

pub const TABS: isize = 1;
pub const SIDEBAR: isize = 2;
pub const SEARCH: isize = 4;
pub const CUSTOM: isize = 5;
pub const BLOCK: isize = 6;
pub const UPDATES: isize = 7;
pub const DEFAULT_BROWSER: isize = 8;
pub const OPEN_FILE: isize = 9;
pub const OPEN_FOLDER: isize = 10;
pub const CHECK_NOW: isize = 11;
pub const MOTION: isize = 14;
/// The list on the left: PANE + its place.
pub const PANE: isize = 100;
pub const CLEAR_HISTORY: isize = 15;
pub const CLEAR_DATA: isize = 16;
pub const SHOW_HISTORY: isize = 17;
/// "Remove" buttons in the site-permissions list are FORGET + row.
pub const FORGET: isize = 1000;
/// Extensions pane: enable checkbox / remove button for extension i, the
/// button for installed Safari extension k, and "add a folder".
pub const EXT_TOGGLE: isize = 2000;
pub const EXT_REMOVE: isize = 3000;
pub const EXT_ADD_SAFARI: isize = 4000;
pub const EXT_ADD_FOLDER: isize = 5000;
/// Connect to the 1Password app.
pub const EXT_BRIDGE: isize = 6000;

/// Search engines offered by name; anything else is "Custom".
pub const ENGINES: &[(&str, &str)] = &[
    ("Google", "https://www.google.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Brave Search", "https://search.brave.com/search?q="),
    ("Kagi", "https://kagi.com/search?q="),
];

/// Names of the panes, in toolbar order.
pub const PANES: &[(&str, &str)] = &[
    ("General", "gearshape"),
    ("Search", "magnifyingglass"),
    ("Privacy", "hand.raised"),
    ("Extensions", "puzzlepiece.extension"),
    ("Advanced", "wrench.and.screwdriver"),
];

/// The window's size, the list of panes on its left, and the margin round
/// what a pane holds.
const SIZE: (f64, f64) = (720.0, 490.0);
const SIDE_W: f64 = 184.0;
const EDGE: f64 = 28.0;
/// Width of a group of rows.
const GROUP_W: f64 = SIZE.0 - SIDE_W - 2.0 * EDGE;
const PAD: f64 = 16.0;
const TEXT: u32 = 0xECEFF4;
const MUTED: u32 = 0xA6AEBC;
const ACCENT: u32 = 0x74A7FF;

/// What the Extensions pane shows for one added extension.
pub struct ExtRow {
    pub name: String,
    pub enabled: bool,
    pub running: bool,
}

pub struct SettingsUi {
    pub window: Retained<NSWindow>,
    panes: Vec<Retained<DimView>>,
    /// The list on the left: each pane's highlight, button and icon.
    names: Vec<(Retained<NSView>, Retained<NSButton>, Retained<NSImageView>)>,
    shown: std::cell::Cell<usize>,
    pub tabs: Retained<NSSegmentedControl>,
    pub sidebar: Retained<NSSwitch>,
    pub search: Retained<NSPopUpButton>,
    pub custom: Retained<NSTextField>,
    custom_group: Retained<DimView>,
    pub block: Retained<NSSwitch>,
    pub updates: Retained<NSSwitch>,
    pub motion: Retained<NSSwitch>,
    default: Retained<NSButton>,
    /// Site permissions: a scrolling list rebuilt from `perms::list()`.
    list: Retained<DimView>,
    scroll: Retained<NSScrollView>,
    /// Extensions: a scrolling list rebuilt by `sync_extensions`.
    ext_list: Retained<DimView>,
    ext_scroll: Retained<NSScrollView>,
    handler: Retained<Handler>,
    /// What each permission row is, so a Remove button can be resolved.
    pub rows: std::cell::RefCell<Vec<(String, String)>>,
}

/// Whether links from other apps open in Dim.
pub fn is_default_browser() -> bool {
    let Some(url) = NSURL::URLWithString(ns_string!("https://example.com")) else { return false };
    let opens = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url).and_then(|u| u.path());
    opens.is_some() && opens == NSBundle::mainBundle().bundleURL().path()
}

fn on(button: &NSSwitch) -> bool {
    button.state() == NSControlStateValueOn
}

fn set(button: &NSSwitch, value: bool) {
    button.setState(if value { NSControlStateValueOn } else { NSControlStateValueOff });
}

/// Makes controls that report to the app with a tag.
struct Make<'a> {
    mtm: MainThreadMarker,
    target: &'a AnyObject,
}

impl Make<'_> {
    fn switch(&self, tag: isize, says: &str) -> Retained<NSSwitch> {
        let b = NSSwitch::new(self.mtm);
        unsafe {
            b.setTarget(Some(self.target));
            b.setAction(Some(sel!(settingChanged:)));
        }
        b.setTag(tag);
        b.setControlSize(NSControlSize::Small);
        b.setAccessibilityLabel(Some(&NSString::from_str(says)));
        b
    }

    fn button(&self, title: &str, tag: isize) -> Retained<NSButton> {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(self.target), Some(sel!(settingChanged:)), self.mtm) };
        b.setTag(tag);
        b
    }

    /// Text that wraps to `w`, and its height.
    fn text(&self, text: &str, size: f64, bold: bool, color: u32, w: f64) -> (Retained<NSTextField>, f64) {
        let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), self.mtm);
        l.setFont(Some(&font(size, false, bold)));
        l.setTextColor(Some(&rgb(color, 1.0)));
        l.setSelectable(false);
        l.setPreferredMaxLayoutWidth(w);
        let h = l.fittingSize().height.ceil();
        (l, h)
    }

    /// One row of a group at `y`: a title, perhaps a note under it, and
    /// controls from the right edge inwards. Returns its height.
    fn row(&self, into: &NSView, y: f64, title: &str, note: &str, controls: &[&NSView]) -> f64 {
        let mut right = GROUP_W - PAD;
        let mut sizes = vec![];
        for c in controls {
            let mut size = c.fittingSize();
            // A list to choose from, or a field, says how wide it wants to be.
            size.width = size.width.max(c.frame().size.width).ceil();
            right -= size.width;
            sizes.push((right, size));
            right -= 8.0;
        }
        let w = right - PAD - 12.0;
        let (name, name_h) = self.text(title, 13.0, false, TEXT, w);
        let (more, more_h) = self.text(note, 11.5, false, MUTED, w);
        let text_h = name_h + if note.is_empty() { 0.0 } else { 2.0 + more_h };
        let tall = sizes.iter().map(|s| s.1.height).fold(0.0, f64::max);
        let h = (text_h + 22.0).max(tall + 16.0).max(44.0).ceil();
        let top = y + ((h - text_h) / 2.0).round();
        name.setFrame(rect(PAD, top, w, name_h));
        into.addSubview(&name);
        if !note.is_empty() {
            more.setFrame(rect(PAD, top + name_h + 2.0, w, more_h));
            into.addSubview(&more);
        }
        for (c, (x, size)) in controls.iter().zip(sizes) {
            c.setFrame(rect(x, y + ((h - size.height) / 2.0).round(), size.width, size.height));
            into.addSubview(c);
        }
        h
    }

    /// The hairline between two rows.
    fn rule(&self, into: &NSView, y: f64) {
        let rule = NSView::new(self.mtm);
        set_bg(&rule, &white(0.07));
        rule.setFrame(rect(PAD, y, GROUP_W - 2.0 * PAD, 1.0));
        into.addSubview(&rule);
    }

    fn group(&self) -> Retained<DimView> {
        let g = DimView::new(self.mtm, Role::None, 0);
        set_bg(&g, &white(0.05));
        set_radius(&g, 12.0);
        g
    }

    /// Fill a group with rows; returns its height.
    fn fill(&self, group: &NSView, rows: &[(&str, &str, &[&NSView])]) -> f64 {
        let mut y = 0.0;
        for (i, (title, note, controls)) in rows.iter().enumerate() {
            if i > 0 {
                self.rule(group, y);
            }
            y += self.row(group, y, title, note, controls);
        }
        y
    }
}

/// One pane being laid out top to bottom.
struct Pane<'a> {
    make: &'a Make<'a>,
    root: Retained<DimView>,
    y: f64,
}

impl<'a> Pane<'a> {
    fn new(make: &'a Make<'a>, name: &str) -> Self {
        let root = DimView::new(make.mtm, Role::None, 0);
        root.setFrame(rect(SIDE_W, 0.0, SIZE.0 - SIDE_W, SIZE.1));
        let title = label(make.mtm, name, &NSFont::systemFontOfSize_weight(22.0, unsafe { NSFontWeightSemibold }), &rgb(TEXT, 1.0));
        title.setFrame(rect(EDGE, 26.0, GROUP_W, 28.0));
        root.addSubview(&title);
        Pane { make, root, y: 70.0 }
    }

    fn group(&mut self, rows: &[(&str, &str, &[&NSView])]) -> Retained<DimView> {
        let g = self.make.group();
        let h = self.make.fill(&g, rows);
        g.setFrame(rect(EDGE, self.y, GROUP_W, h));
        self.root.addSubview(&g);
        self.y += h + 14.0;
        g
    }

    fn heading(&mut self, text: &str) {
        let l = label(self.make.mtm, text, &font(12.0, false, true), &rgb(MUTED, 1.0));
        l.setFrame(rect(EDGE + 2.0, self.y + 6.0, GROUP_W, 16.0));
        self.root.addSubview(&l);
        self.y += 28.0;
    }

    /// A list that scrolls, down to the window's bottom margin.
    fn list(&mut self, below: f64) -> (Retained<NSScrollView>, Retained<DimView>) {
        let scroll = NSScrollView::new(self.make.mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setFrame(rect(EDGE, self.y, GROUP_W, SIZE.1 - below - self.y));
        set_radius(&scroll, 12.0);
        let list = DimView::new(self.make.mtm, Role::None, 0);
        scroll.setDocumentView(Some(&list));
        self.root.addSubview(&scroll);
        self.y = SIZE.1 - below;
        (scroll, list)
    }
}

impl SettingsUi {
    pub fn new(mtm: MainThreadMarker, handler: &Handler) -> Self {
        let make = Make { mtm, target: handler };
        let action = Some(sel!(settingChanged:));

        let mut p = Pane::new(&make, PANES[0].0);
        let labels = NSArray::from_retained_slice(&[NSString::from_str("Top"), NSString::from_str("Sidebar")]);
        let tabs = unsafe { NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(&labels, NSSegmentSwitchTracking::SelectOne, Some(make.target), action, mtm) };
        tabs.setTag(TABS);
        let sidebar = make.switch(SIDEBAR, "Keep the sidebar open");
        let motion = make.switch(MOTION, "Animations and trackpad feedback");
        let updates = make.switch(UPDATES, "Update automatically");
        let check = make.button("Check Now…", CHECK_NOW);
        let default = make.button("Make Default…", DEFAULT_BROWSER);
        p.group(&[
            ("Tabs", "", &[&tabs]),
            ("Keep the sidebar open", "When it’s closed, move the pointer to the window’s left edge to bring it back.", &[&sidebar]),
        ]);
        p.group(&[("Animations and trackpad feedback", "Always off when your Mac’s Reduce Motion is on.", &[&motion])]);
        p.group(&[("Default browser", "Links from other apps open in Dim.", &[&default])]);
        let version = format!("You have Dim {}.", env!("CARGO_PKG_VERSION"));
        p.group(&[("Check for updates automatically", "", &[&updates]), ("Updates", &version, &[&check])]);
        let mut panes = vec![p.root];

        let mut p = Pane::new(&make, PANES[1].0);
        let search = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(0.0, 0.0, 170.0, 26.0), false);
        for (name, _) in ENGINES {
            search.addItemWithTitle(&NSString::from_str(name));
        }
        search.addItemWithTitle(ns_string!("Custom…"));
        let custom = NSTextField::textFieldWithString(ns_string!(""), mtm);
        custom.setPlaceholderString(Some(ns_string!("https://example.com/search?q=")));
        custom.setFrame(rect(0.0, 0.0, 250.0, 22.0));
        unsafe {
            search.setTarget(Some(make.target));
            search.setAction(action);
            custom.setTarget(Some(make.target));
            custom.setAction(action);
        }
        search.setAccessibilityLabel(Some(ns_string!("Search with")));
        custom.setAccessibilityLabel(Some(ns_string!("Search address")));
        search.setTag(SEARCH);
        custom.setTag(CUSTOM);
        p.group(&[("Search with", "Used when what you type isn’t an address.", &[&search])]);
        let custom_group = p.group(&[("Search address", "Your words go at the end of it.", &[&custom])]);
        panes.push(p.root);

        let mut p = Pane::new(&make, PANES[2].0);
        let block = make.switch(BLOCK, "Block ads and trackers");
        let show = make.button("Show", SHOW_HISTORY);
        let clear = make.button("Clear…", CLEAR_HISTORY);
        let data = make.button("Clear All…", CLEAR_DATA);
        p.group(&[("Block ads and trackers", "Uses EasyList and EasyPrivacy. Reload a page to see a change.", &[&block])]);
        p.group(&[
            ("History", "", &[&clear, &show]),
            ("Website data", "Clearing it signs you out of every site. For one site, use Clear This Site’s Data in the History menu.", &[&data]),
        ]);
        p.heading("Site permissions");
        let (scroll, list) = p.list(EDGE);
        panes.push(p.root);

        let mut p = Pane::new(&make, PANES[3].0);
        let (ext_scroll, ext_list) = p.list(EDGE);
        panes.push(p.root);

        let mut p = Pane::new(&make, PANES[4].0);
        let file = make.button("Open…", OPEN_FILE);
        let folder = make.button("Show in Finder", OPEN_FOLDER);
        p.group(&[
            ("Settings file", "Every setting is in config.json. Changes made there count from the next launch.", &[&file]),
            ("Dim’s data", "Tabs, spaces, ink, history, downloads and blocking lists.", &[&folder]),
        ]);
        panes.push(p.root);

        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::FullSizeContentView;
        let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect(0.0, 0.0, SIZE.0, SIZE.1), style, NSBackingStoreType::Buffered, false) };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(ns_string!("Settings"));
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setMovableByWindowBackground(true);
        window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());

        let root = DimView::new(mtm, Role::None, 0);
        set_bg(&root, &rgb(0x1B1C20, 1.0));
        let side = NSView::new(mtm);
        set_bg(&side, &rgb(0x141519, 1.0));
        side.setFrame(rect(0.0, 0.0, SIDE_W, SIZE.1));
        root.addSubview(&side);
        let edge = NSView::new(mtm);
        set_bg(&edge, &white(0.08));
        edge.setFrame(rect(SIDE_W - 1.0, 0.0, 1.0, SIZE.1));
        root.addSubview(&edge);
        let mut names = vec![];
        for (i, (name, icon)) in PANES.iter().enumerate() {
            let y = 58.0 + i as f64 * 34.0;
            let pill = NSView::new(mtm);
            set_radius(&pill, 8.0);
            pill.setFrame(rect(12.0, y, SIDE_W - 25.0, 30.0));
            let image = symbol(mtm, icon, 13.0, &rgb(MUTED, 1.0));
            image.setFrame(rect(20.0, y, 22.0, 30.0));
            let b = make.button(name, PANE + i as isize);
            b.setBordered(false);
            b.setAlignment(NSTextAlignment::Left);
            b.setFont(Some(&font(13.0, false, true)));
            // The name starts after the icon; the whole pill is clickable.
            b.setFrame(rect(48.0, y, SIDE_W - 61.0, 30.0));
            for v in [&pill, &*image as &NSView, &*b as &NSView] {
                root.addSubview(v);
            }
            names.push((pill, b, image));
        }
        for p in &panes {
            root.addSubview(p);
        }
        window.setContentView(Some(&root));
        window.center();
        let ui = Self {
            window, panes, names, shown: std::cell::Cell::new(0), tabs, sidebar, motion, search, custom, custom_group, block, updates, default,
            list, scroll, ext_list, ext_scroll, handler: handler.retain(), rows: Default::default(),
        };
        ui.show_pane(0);
        ui.sync_permissions();
        ui
    }

    /// Show the config in the controls.
    pub fn sync(&self, config: &Config) {
        self.tabs.setSelectedSegment(if config.vertical_tabs { 1 } else { 0 });
        set(&self.sidebar, config.sidebar_visible);
        self.sidebar.setEnabled(config.vertical_tabs);
        self.sidebar.setAlphaValue(if config.vertical_tabs { 1.0 } else { 0.35 });
        let engine = ENGINES.iter().position(|e| e.1 == config.search_url);
        self.search.selectItemAtIndex(engine.unwrap_or(ENGINES.len()) as isize);
        self.show_custom(engine.is_none());
        if engine.is_none() && self.custom.currentEditor().is_none() {
            self.custom.setStringValue(&NSString::from_str(&config.search_url));
        }
        set(&self.block, config.block_trackers);
        set(&self.updates, config.check_for_updates);
        set(&self.motion, config.motion);
    }

    /// The address of a search engine that is not in the list.
    pub fn show_custom(&self, on: bool) {
        self.custom_group.setHidden(!on);
    }

    pub fn sync_default(&self) {
        let yes = is_default_browser();
        self.default.setEnabled(!yes);
        self.default.setTitle(if yes { ns_string!("Is Default") } else { ns_string!("Make Default…") });
    }

    /// Which pane is showing, and switching to one.
    pub fn pane(&self) -> usize {
        self.shown.get()
    }

    pub fn show_pane(&self, index: usize) {
        if index >= self.panes.len() {
            return;
        }
        self.shown.set(index);
        for (i, p) in self.panes.iter().enumerate() {
            p.setHidden(i != index);
        }
        for (i, (pill, name, icon)) in self.names.iter().enumerate() {
            let here = i == index;
            set_bg(pill, &white(if here { 0.1 } else { 0.0 }));
            let color = rgb(if here { TEXT } else { MUTED }, 1.0);
            name.setContentTintColor(Some(&color));
            icon.setContentTintColor(Some(&*if here { rgb(ACCENT, 1.0) } else { color }));
            name.setAccessibilitySelected(here);
        }
    }

    fn make(&self) -> Make<'_> {
        Make { mtm: MainThreadMarker::new().expect("main thread"), target: &self.handler }
    }

    fn clear(list: &DimView) {
        for v in list.subviews().iter() {
            v.removeFromSuperview();
        }
    }

    /// Put a panel of height `h` behind the rows from `y`.
    fn panel(&self, list: &DimView, y: f64, h: f64) {
        let g = self.make().group();
        g.setFrame(rect(0.0, y, GROUP_W, h));
        list.addSubview_positioned_relativeTo(&g, NSWindowOrderingMode::Below, None);
    }

    /// Size a rebuilt list, and show it from its top.
    fn sized(scroll: &NSScrollView, list: &DimView, h: f64) {
        list.setFrame(rect(0.0, 0.0, GROUP_W, h.max(scroll.frame().size.height)));
    }

    /// Rebuild the list of remembered camera/microphone/location answers.
    pub fn sync_permissions(&self) {
        Self::clear(&self.list);
        let make = self.make();
        let entries = crate::perms::list();
        let mut y = 0.0;
        if entries.is_empty() {
            y += make.row(&self.list, y, "None yet", "Sites that ask for your camera, microphone or location are listed here.", &[]);
        }
        for (i, (origin, what, allowed)) in entries.iter().enumerate() {
            if i > 0 {
                make.rule(&self.list, y);
            }
            let host = origin.split("://").nth(1).unwrap_or(origin);
            let mut kind = what.clone();
            if let Some(c) = kind.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            let answer = format!("{kind} {}", if *allowed { "allowed" } else { "blocked" });
            let remove = make.button("Remove", FORGET + i as isize);
            y += make.row(&self.list, y, host, &answer, &[&remove]);
        }
        self.panel(&self.list, 0.0, y);
        Self::sized(&self.scroll, &self.list, y);
        *self.rows.borrow_mut() = entries.into_iter().map(|e| (e.0, e.1)).collect();
    }

    /// Rebuild the Extensions pane: the ones added, then the ways to add
    /// more (`safari` are installed Safari extensions not yet added, as
    /// (index for EXT_ADD_SAFARI, name)).
    /// `bridge` offers the 1Password extension that works with its Mac app.
    pub fn sync_extensions(&self, added: &[ExtRow], safari: &[(usize, String)], bridge: bool) {
        Self::clear(&self.ext_list);
        let make = self.make();
        let list = &self.ext_list;
        let mut y = 0.0;
        if added.is_empty() {
            y += make.row(list, y, "No extensions yet", "Add one below.", &[]);
        }
        for (i, e) in added.iter().enumerate() {
            if i > 0 {
                make.rule(list, y);
            }
            let switch = make.switch(EXT_TOGGLE + i as isize, &e.name);
            set(&switch, e.enabled);
            let remove = make.button("Remove", EXT_REMOVE + i as isize);
            let note = if e.enabled && !e.running { "Could not start" } else { "" };
            y += make.row(list, y, &e.name, note, &[&switch, &remove]);
        }
        self.panel(list, 0.0, y);
        y += 14.0;
        let heading = label(make.mtm, "Add more", &font(12.0, false, true), &rgb(MUTED, 1.0));
        heading.setFrame(rect(2.0, y + 6.0, GROUP_W, 16.0));
        list.addSubview(&heading);
        y += 28.0;
        let top = y;
        for (k, name) in safari {
            let add = make.button("Add…", EXT_ADD_SAFARI + *k as isize);
            y += make.row(list, y, name, "Installed on this Mac for Safari", &[&add]);
            make.rule(list, y);
        }
        if bridge {
            let add = make.button("Add…", EXT_BRIDGE);
            y += make.row(list, y, "1Password", "Works with its Mac app and Touch ID", &[&add]);
            make.rule(list, y);
        }
        let unpacked = make.button("Choose Folder…", EXT_ADD_FOLDER);
        y += make.row(list, y, "Add an Unpacked Extension", "A folder with a manifest.json in it", &[&unpacked]);
        self.panel(list, top, y - top);
        Self::sized(&self.ext_scroll, list, y);
    }

    /// Text of the Extensions pane's rows, for tests.
    pub fn extension_texts(&self) -> Vec<String> {
        self.ext_list
            .subviews()
            .iter()
            .filter_map(|v| v.downcast::<NSControl>().ok())
            .map(|c| if let Some(b) = c.downcast_ref::<NSButton>() { b.title().to_string() } else { c.stringValue().to_string() })
            .collect()
    }

    pub fn tabs_vertical(&self) -> bool {
        self.tabs.selectedSegment() == 1
    }

    pub fn sidebar_open(&self) -> bool {
        on(&self.sidebar)
    }

    pub fn motion_on(&self) -> bool {
        on(&self.motion)
    }

    pub fn block_on(&self) -> bool {
        on(&self.block)
    }

    pub fn updates_on(&self) -> bool {
        on(&self.updates)
    }

    /// The chosen search URL: a named engine, or the custom field if it
    /// holds a web address. `None` while "Custom…" has nothing usable yet.
    pub fn search_url(&self) -> Option<String> {
        let i = self.search.indexOfSelectedItem();
        if let Some(e) = usize::try_from(i).ok().and_then(|i| ENGINES.get(i)) {
            return Some(e.1.to_string());
        }
        let text = self.custom.stringValue().to_string();
        let text = text.trim();
        (text.starts_with("http://") || text.starts_with("https://")).then(|| text.to_string())
    }
}
