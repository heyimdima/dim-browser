//! The Settings window (⌘,): a toolbar of panes over `config.json`.
//!
//!   General · Search · Privacy · Extensions · Advanced
//!
//! Every control sends `settingChanged:` with its tag; the app reads the
//! control, updates the config and applies it at once. There is no Save
//! button.

use crate::handler::Handler;
use crate::store::Config;
use crate::views::{DimView, Role, font, label, rect, rgb, symbol_image};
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

const W: f64 = 520.0;
const LABEL_W: f64 = 150.0;
const X: f64 = 170.0;
const MUTED: u32 = 0x8F98A8;
const FAINT: u32 = 0x5B6474;
const TEXT: u32 = 0xE3E7ED;

/// What the Extensions pane shows for one added extension.
pub struct ExtRow {
    pub name: String,
    pub enabled: bool,
    pub running: bool,
}

pub struct SettingsUi {
    pub window: Retained<NSWindow>,
    panes: Retained<NSTabViewController>,
    pub tabs: Retained<NSSegmentedControl>,
    pub sidebar: Retained<NSButton>,
    pub search: Retained<NSPopUpButton>,
    pub custom: Retained<NSTextField>,
    pub block: Retained<NSButton>,
    pub updates: Retained<NSButton>,
    pub motion: Retained<NSButton>,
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

fn on(button: &NSButton) -> bool {
    button.state() == NSControlStateValueOn
}

fn set(button: &NSButton, value: bool) {
    button.setState(if value { NSControlStateValueOn } else { NSControlStateValueOff });
}

/// One pane being laid out top to bottom.
struct Pane<'a> {
    mtm: MainThreadMarker,
    root: Retained<DimView>,
    target: &'a AnyObject,
    y: f64,
}

impl<'a> Pane<'a> {
    fn new(mtm: MainThreadMarker, target: &'a AnyObject) -> Self {
        Self { mtm, root: DimView::new(mtm, Role::None, 0), target, y: 26.0 }
    }

    /// A right-aligned caption in the left column, on the current row.
    fn caption(&self, text: &str) {
        let l = label(self.mtm, text, &font(13.0, false, false), &rgb(MUTED, 1.0));
        l.setAlignment(NSTextAlignment::Right);
        l.setFrame(rect(0.0, self.y + 3.0, LABEL_W, 18.0));
        self.root.addSubview(&l);
    }

    /// Small grey explanation under the previous control.
    fn note(&mut self, text: &str) {
        let l = label(self.mtm, text, &font(11.5, false, false), &rgb(FAINT, 1.0));
        l.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        l.setMaximumNumberOfLines(3);
        l.setFrame(rect(X, self.y, W - X - 28.0, 32.0));
        self.root.addSubview(&l);
        self.y += 40.0;
    }

    fn checkbox(&mut self, title: &str, tag: isize) -> Retained<NSButton> {
        let b = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(title), Some(self.target), Some(sel!(settingChanged:)), self.mtm) };
        b.setTag(tag);
        b.setFrame(rect(X, self.y, W - X - 20.0, 22.0));
        self.root.addSubview(&b);
        self.y += 30.0;
        b
    }

    fn button(&mut self, title: &str, tag: isize) {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(self.target), Some(sel!(settingChanged:)), self.mtm) };
        b.setTag(tag);
        b.setFrame(rect(X - 6.0, self.y - 2.0, 260.0, 30.0));
        self.root.addSubview(&b);
        self.y += 36.0;
    }

    /// A bordered scrolling list filling the rest of the row.
    fn list(&mut self, height: f64) -> (Retained<NSScrollView>, Retained<DimView>) {
        let scroll = NSScrollView::new(self.mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setBorderType(NSBorderType::LineBorder);
        scroll.setFrame(rect(24.0, self.y, W - 48.0, height));
        let list = DimView::new(self.mtm, Role::None, 0);
        scroll.setDocumentView(Some(&list));
        self.root.addSubview(&scroll);
        self.y += height + 12.0;
        (scroll, list)
    }

    /// Wrap the pane up as a toolbar tab.
    fn finish(self, panes: &NSTabViewController, name: &str, symbol: &str) {
        let height = self.y + 18.0;
        self.root.setFrame(rect(0.0, 0.0, W, height));
        let controller = NSViewController::new(self.mtm);
        controller.setView(&self.root);
        controller.setTitle(Some(&NSString::from_str(name)));
        controller.setPreferredContentSize(NSSize::new(W, height));
        let item = NSTabViewItem::tabViewItemWithViewController(&controller);
        item.setLabel(&NSString::from_str(name));
        item.setImage(symbol_image(symbol, 15.0).as_deref());
        panes.addTabViewItem(&item);
    }
}

impl SettingsUi {
    pub fn new(mtm: MainThreadMarker, handler: &Handler) -> Self {
        let target: &AnyObject = handler;
        let action = Some(sel!(settingChanged:));
        let panes = NSTabViewController::new(mtm);
        panes.setTabStyle(NSTabViewControllerTabStyle::Toolbar);

        // General
        let mut p = Pane::new(mtm, target);
        p.caption("Tabs");
        let labels = NSArray::from_retained_slice(&[NSString::from_str("Top bar"), NSString::from_str("Sidebar")]);
        let tabs = unsafe { NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(&labels, NSSegmentSwitchTracking::SelectOne, Some(target), action, mtm) };
        tabs.setTag(TABS);
        tabs.setFrame(rect(X - 2.0, p.y - 2.0, 190.0, 26.0));
        p.root.addSubview(&tabs);
        p.y += 34.0;
        let sidebar = p.checkbox("Keep the sidebar open", SIDEBAR);
        p.note("When it is closed, move the pointer to the window’s left edge to bring it back. Drag its edge to resize it.");
        p.caption("Motion");
        let motion = p.checkbox("Animations and trackpad feedback", MOTION);
        p.note("Brief movement when you switch spaces, move tabs or open the sidebar, with a light tap for spaces and tabs. Follows the system’s Reduce Motion setting.");
        p.caption("Default browser");
        p.button("Make Dim the Default Browser…", DEFAULT_BROWSER);
        p.y += 8.0;
        p.caption("Updates");
        let updates = p.checkbox("Check for updates automatically", UPDATES);
        p.button("Check Now…", CHECK_NOW);
        p.finish(&panes, PANES[0].0, PANES[0].1);

        // Search
        let mut p = Pane::new(mtm, target);
        p.caption("Search with");
        let search = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(X - 3.0, p.y - 2.0, 220.0, 26.0), false);
        for (name, _) in ENGINES {
            search.addItemWithTitle(&NSString::from_str(name));
        }
        search.addItemWithTitle(ns_string!("Custom…"));
        unsafe {
            search.setTarget(Some(target));
            search.setAction(action);
        }
        search.setTag(SEARCH);
        p.root.addSubview(&search);
        p.y += 34.0;
        let custom = NSTextField::textFieldWithString(ns_string!(""), mtm);
        custom.setPlaceholderString(Some(ns_string!("https://example.com/search?q=")));
        custom.setFrame(rect(X, p.y, W - X - 28.0, 22.0));
        unsafe {
            custom.setTarget(Some(target));
            custom.setAction(action);
        }
        custom.setTag(CUSTOM);
        p.root.addSubview(&custom);
        p.y += 32.0;
        p.note("Used when what you type in the palette is not an address. For a custom engine, give the address that your search words are added to.");
        p.finish(&panes, PANES[1].0, PANES[1].1);

        // Privacy
        let mut p = Pane::new(mtm, target);
        p.caption("Blocking");
        let block = p.checkbox("Block ads and trackers", BLOCK);
        p.note("Uses EasyList and EasyPrivacy, refreshed every few days. Reload a page to apply a change.");
        p.caption("History");
        p.button("Show History", SHOW_HISTORY);
        p.button("Clear History…", CLEAR_HISTORY);
        p.caption("Website data");
        p.button("Clear All Website Data…", CLEAR_DATA);
        p.note("Signs you out of sites and removes what they stored. One site can be cleared from History → Clear This Site’s Data.");
        let heading = label(mtm, "Site permissions", &font(13.0, false, true), &rgb(TEXT, 1.0));
        heading.setFrame(rect(24.0, p.y, 300.0, 18.0));
        p.root.addSubview(&heading);
        p.y += 26.0;
        let (scroll, list) = p.list(130.0);
        p.finish(&panes, PANES[2].0, PANES[2].1);

        // Extensions
        let mut p = Pane::new(mtm, target);
        p.y = 20.0;
        let (ext_scroll, ext_list) = p.list(250.0);
        p.finish(&panes, PANES[3].0, PANES[3].1);

        // Advanced
        let mut p = Pane::new(mtm, target);
        p.caption("Settings file");
        p.button("Open config.json…", OPEN_FILE);
        p.note("Every setting lives in this file; edits take effect the next time Dim starts.");
        p.caption("Data");
        p.button("Show Dim’s Data Folder", OPEN_FOLDER);
        p.note("Tabs, spaces, history, downloads and filter lists are kept here.");
        p.finish(&panes, PANES[4].0, PANES[4].1);

        let window = NSWindow::windowWithContentViewController(&panes);
        window.setStyleMask(NSWindowStyleMask::Titled | NSWindowStyleMask::Closable);
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(ns_string!("Settings"));
        window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        window.center();
        let ui = Self { window, panes, tabs, sidebar, motion, search, custom, block, updates, list, scroll, ext_list, ext_scroll, handler: handler.retain(), rows: Default::default() };
        ui.sync_permissions();
        ui
    }

    /// Show the config in the controls.
    pub fn sync(&self, config: &Config) {
        self.tabs.setSelectedSegment(if config.vertical_tabs { 1 } else { 0 });
        set(&self.sidebar, config.sidebar_visible);
        self.sidebar.setEnabled(config.vertical_tabs);
        let engine = ENGINES.iter().position(|e| e.1 == config.search_url);
        self.search.selectItemAtIndex(engine.unwrap_or(ENGINES.len()) as isize);
        self.custom.setHidden(engine.is_some());
        if engine.is_none() && self.custom.currentEditor().is_none() {
            self.custom.setStringValue(&NSString::from_str(&config.search_url));
        }
        set(&self.block, config.block_trackers);
        set(&self.updates, config.check_for_updates);
        set(&self.motion, config.motion);
    }

    /// Which pane is showing, and switching to one.
    pub fn pane(&self) -> usize {
        self.panes.selectedTabViewItemIndex().max(0) as usize
    }

    pub fn show_pane(&self, index: usize) {
        if index < PANES.len() {
            self.panes.setSelectedTabViewItemIndex(index as isize);
        }
    }

    fn clear(list: &DimView) {
        for v in list.subviews().iter() {
            v.removeFromSuperview();
        }
    }

    fn empty_note(&self, list: &DimView, w: f64, text: &str) {
        let mtm = MainThreadMarker::new().expect("main thread");
        let none = label(mtm, text, &font(12.0, false, false), &rgb(FAINT, 1.0));
        none.setFrame(rect(10.0, 10.0, w - 20.0, 34.0));
        none.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        none.setMaximumNumberOfLines(2);
        list.addSubview(&none);
    }

    fn small_button(&self, title: &str, tag: isize, frame: NSRect) -> Retained<NSButton> {
        let mtm = MainThreadMarker::new().expect("main thread");
        let target: &AnyObject = &self.handler;
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(sel!(settingChanged:)), mtm) };
        b.setTag(tag);
        b.setControlSize(NSControlSize::Small);
        b.setFrame(frame);
        b
    }

    /// Rebuild the list of remembered camera/microphone/location answers.
    pub fn sync_permissions(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        Self::clear(&self.list);
        let entries = crate::perms::list();
        let w = self.scroll.frame().size.width - 2.0;
        let row_h = 28.0;
        self.list.setFrame(rect(0.0, 0.0, w, (entries.len() as f64 * row_h).max(self.scroll.frame().size.height - 2.0)));
        if entries.is_empty() {
            self.empty_note(&self.list, w, "No site has asked for your camera, microphone or location yet.");
        }
        for (i, (origin, what, allowed)) in entries.iter().enumerate() {
            let host = origin.split("://").nth(1).unwrap_or(origin);
            let text = format!("{host} — {what}: {}", if *allowed { "allowed" } else { "blocked" });
            let l = label(mtm, &text, &font(12.5, false, false), &rgb(TEXT, 1.0));
            l.setFrame(rect(10.0, i as f64 * row_h + 6.0, w - 100.0, 16.0));
            self.list.addSubview(&l);
            self.list.addSubview(&self.small_button("Remove", FORGET + i as isize, rect(w - 84.0, i as f64 * row_h + 2.0, 76.0, 22.0)));
        }
        *self.rows.borrow_mut() = entries.into_iter().map(|e| (e.0, e.1)).collect();
    }

    /// Rebuild the Extensions pane: the ones added, then the ways to add
    /// more (`safari` are installed Safari extensions not yet added, as
    /// (index for EXT_ADD_SAFARI, name)).
    /// `bridge` names the browser whose 1Password extension can be used.
    pub fn sync_extensions(&self, added: &[ExtRow], safari: &[(usize, String)], bridge: Option<&str>) {
        let mtm = MainThreadMarker::new().expect("main thread");
        let target: &AnyObject = &self.handler;
        Self::clear(&self.ext_list);
        let w = self.ext_scroll.frame().size.width - 2.0;
        let row_h = 32.0;
        let rows = added.len().max(1) + 1 + safari.len() + bridge.iter().count() + 1;
        self.ext_list.setFrame(rect(0.0, 0.0, w, (rows as f64 * row_h + 8.0).max(self.ext_scroll.frame().size.height - 2.0)));
        let mut y = 4.0;
        if added.is_empty() {
            self.empty_note(&self.ext_list, w, "You don’t have any extensions yet.");
            y += row_h;
        }
        for (i, e) in added.iter().enumerate() {
            let title = if e.enabled && !e.running { format!("{} (could not start)", e.name) } else { e.name.clone() };
            let b = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(&title), Some(target), Some(sel!(settingChanged:)), mtm) };
            b.setTag(EXT_TOGGLE + i as isize);
            set(&b, e.enabled);
            b.setFrame(rect(10.0, y + 5.0, w - 110.0, 20.0));
            self.ext_list.addSubview(&b);
            self.ext_list.addSubview(&self.small_button("Remove", EXT_REMOVE + i as isize, rect(w - 84.0, y + 4.0, 76.0, 22.0)));
            y += row_h;
        }
        let rule = NSView::new(mtm);
        crate::views::set_bg(&rule, &crate::views::white(0.08));
        rule.setFrame(rect(10.0, y + 4.0, w - 20.0, 1.0));
        self.ext_list.addSubview(&rule);
        y += 14.0;
        for (k, name) in safari {
            let l = label(mtm, &format!("{name} — installed for Safari"), &font(12.5, false, false), &rgb(MUTED, 1.0));
            l.setFrame(rect(10.0, y + 7.0, w - 100.0, 16.0));
            self.ext_list.addSubview(&l);
            self.ext_list.addSubview(&self.small_button("Add…", EXT_ADD_SAFARI + *k as isize, rect(w - 84.0, y + 4.0, 76.0, 22.0)));
            y += row_h;
        }
        if let Some(browser) = bridge {
            let l = label(mtm, &format!("1Password with its Mac app and Touch ID — from {browser}"), &font(12.5, false, false), &rgb(MUTED, 1.0));
            l.setFrame(rect(10.0, y + 7.0, w - 100.0, 16.0));
            self.ext_list.addSubview(&l);
            self.ext_list.addSubview(&self.small_button("Add…", EXT_BRIDGE, rect(w - 84.0, y + 4.0, 76.0, 22.0)));
            y += row_h;
        }
        self.ext_list.addSubview(&self.small_button("Add an Unpacked Extension…", EXT_ADD_FOLDER, rect(8.0, y + 4.0, 210.0, 22.0)));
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
