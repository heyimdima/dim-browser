//! The Settings window (⌘,): native controls over `config.json`.
//!
//! Every control sends `settingChanged:` with its tag; the app reads the
//! control, updates the config and applies it at once. There is no Save
//! button.

use crate::handler::Handler;
use crate::store::Config;
use crate::views::{DimView, Role, font, label, rect, rgb};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, Message, sel};
use objc2_app_kit::*;
use objc2_foundation::*;

pub const TABS: isize = 1;
pub const SIDEBAR: isize = 2;
pub const WIDTH: isize = 3;
pub const SEARCH: isize = 4;
pub const CUSTOM: isize = 5;
pub const BLOCK: isize = 6;
pub const UPDATES: isize = 7;
pub const DEFAULT_BROWSER: isize = 8;
pub const OPEN_FILE: isize = 9;
/// "Remove" buttons in the site-permissions list are FORGET + row.
pub const FORGET: isize = 1000;

/// Search engines offered by name; anything else is "Custom".
pub const ENGINES: &[(&str, &str)] = &[
    ("Google", "https://www.google.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Brave Search", "https://search.brave.com/search?q="),
    ("Kagi", "https://kagi.com/search?q="),
];

const W: f64 = 480.0;
const LABEL_W: f64 = 150.0;
const X: f64 = 170.0;

pub struct SettingsUi {
    pub window: Retained<NSWindow>,
    pub tabs: Retained<NSSegmentedControl>,
    pub sidebar: Retained<NSButton>,
    pub width: Retained<NSSlider>,
    width_text: Retained<NSTextField>,
    pub search: Retained<NSPopUpButton>,
    pub custom: Retained<NSTextField>,
    pub block: Retained<NSButton>,
    pub updates: Retained<NSButton>,
    /// Site permissions: a scrolling list rebuilt from `perms::list()`.
    list: Retained<DimView>,
    scroll: Retained<NSScrollView>,
    handler: Retained<Handler>,
    /// What each row is, so a Remove button can be resolved.
    pub rows: std::cell::RefCell<Vec<(String, String)>>,
}

fn on(button: &NSButton) -> bool {
    button.state() == NSControlStateValueOn
}

fn set(button: &NSButton, value: bool) {
    button.setState(if value { NSControlStateValueOn } else { NSControlStateValueOff });
}

impl SettingsUi {
    pub fn new(mtm: MainThreadMarker, handler: &Handler) -> Self {
        let target: &AnyObject = handler;
        let action = Some(sel!(settingChanged:));
        let root = DimView::new(mtm, Role::None, 0);
        let mut y = 24.0;
        let caption = |text: &str, y: f64| {
            let l = label(mtm, text, &font(13.0, false, false), &rgb(0x8F98A8, 1.0));
            l.setAlignment(NSTextAlignment::Right);
            l.setFrame(rect(0.0, y + 3.0, LABEL_W, 18.0));
            root.addSubview(&l);
        };
        let checkbox = |title: &str, tag: isize, y: f64| {
            let b = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(title), Some(target), action, mtm) };
            b.setTag(tag);
            b.setFrame(rect(X, y, W - X - 20.0, 22.0));
            root.addSubview(&b);
            b
        };
        let button = |title: &str, tag: isize, y: f64| {
            let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), action, mtm) };
            b.setTag(tag);
            b.setFrame(rect(X - 6.0, y, 250.0, 30.0));
            root.addSubview(&b);
        };

        caption("Tabs", y);
        let labels = NSArray::from_retained_slice(&[NSString::from_str("Top bar"), NSString::from_str("Sidebar")]);
        let tabs = unsafe { NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(&labels, NSSegmentSwitchTracking::SelectOne, Some(target), action, mtm) };
        tabs.setTag(TABS);
        tabs.setFrame(rect(X - 2.0, y - 2.0, 190.0, 26.0));
        root.addSubview(&tabs);
        y += 32.0;
        let sidebar = checkbox("Keep the sidebar open", SIDEBAR, y);
        y += 30.0;
        caption("Sidebar width", y);
        let width = unsafe { NSSlider::sliderWithValue_minValue_maxValue_target_action(280.0, 160.0, 520.0, Some(target), action, mtm) };
        width.setTag(WIDTH);
        width.setContinuous(true);
        width.setFrame(rect(X, y, 200.0, 22.0));
        root.addSubview(&width);
        let width_text = label(mtm, "", &font(12.0, true, false), &rgb(0x8F98A8, 1.0));
        width_text.setFrame(rect(X + 210.0, y + 3.0, 80.0, 18.0));
        root.addSubview(&width_text);
        y += 44.0;

        caption("Search with", y);
        let search = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), rect(X - 3.0, y - 2.0, 200.0, 26.0), false);
        for (name, _) in ENGINES {
            search.addItemWithTitle(&NSString::from_str(name));
        }
        search.addItemWithTitle(ns_string!("Custom…"));
        unsafe {
            search.setTarget(Some(target));
            search.setAction(action);
        }
        search.setTag(SEARCH);
        root.addSubview(&search);
        y += 32.0;
        let custom = NSTextField::textFieldWithString(ns_string!(""), mtm);
        custom.setPlaceholderString(Some(ns_string!("https://example.com/search?q=")));
        custom.setFrame(rect(X, y, W - X - 24.0, 22.0));
        unsafe {
            custom.setTarget(Some(target));
            custom.setAction(action);
        }
        custom.setTag(CUSTOM);
        root.addSubview(&custom);
        y += 44.0;

        caption("Privacy", y);
        let block = checkbox("Block ads and trackers", BLOCK, y);
        y += 38.0;
        caption("Updates", y);
        let updates = checkbox("Check for updates automatically", UPDATES, y);
        y += 44.0;
        button("Make Dim the Default Browser…", DEFAULT_BROWSER, y);
        y += 34.0;
        button("Open Settings File…", OPEN_FILE, y);
        y += 50.0;

        caption("Site permissions", y);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setBorderType(NSBorderType::LineBorder);
        scroll.setFrame(rect(X, y, W - X - 24.0, 120.0));
        let list = DimView::new(mtm, Role::None, 0);
        scroll.setDocumentView(Some(&list));
        root.addSubview(&scroll);
        y += 140.0;

        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, W, y),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(ns_string!("Settings"));
        window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        window.setContentView(Some(&root));
        window.center();
        let ui = Self { window, tabs, sidebar, width, width_text, search, custom, block, updates, list, scroll, handler: handler.retain(), rows: Default::default() };
        ui.sync_permissions();
        ui
    }

    /// Show the config in the controls.
    pub fn sync(&self, config: &Config) {
        self.tabs.setSelectedSegment(if config.vertical_tabs { 1 } else { 0 });
        set(&self.sidebar, config.sidebar_visible);
        self.sidebar.setEnabled(config.vertical_tabs);
        self.width.setEnabled(config.vertical_tabs);
        self.width.setDoubleValue(config.sidebar_width as f64);
        self.width_text.setStringValue(&NSString::from_str(&format!("{} px", config.sidebar_width)));
        let engine = ENGINES.iter().position(|e| e.1 == config.search_url);
        self.search.selectItemAtIndex(engine.unwrap_or(ENGINES.len()) as isize);
        self.custom.setHidden(engine.is_some());
        if engine.is_none() && self.custom.currentEditor().is_none() {
            self.custom.setStringValue(&NSString::from_str(&config.search_url));
        }
        set(&self.block, config.block_trackers);
        set(&self.updates, config.check_for_updates);
    }

    /// Rebuild the list of remembered camera/microphone/location answers.
    pub fn sync_permissions(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        for v in self.list.subviews().iter() {
            v.removeFromSuperview();
        }
        let entries = crate::perms::list();
        let w = self.scroll.frame().size.width - 2.0;
        let row_h = 26.0;
        self.list.setFrame(rect(0.0, 0.0, w, (entries.len().max(1) as f64 * row_h).max(118.0)));
        if entries.is_empty() {
            let none = label(mtm, "No site has asked for your camera, microphone or location yet.", &font(11.5, false, false), &rgb(0x5B6474, 1.0));
            none.setFrame(rect(8.0, 8.0, w - 16.0, 34.0));
            none.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
            none.setMaximumNumberOfLines(2);
            self.list.addSubview(&none);
        }
        let target: &AnyObject = &self.handler;
        for (i, (origin, what, allowed)) in entries.iter().enumerate() {
            let host = origin.split("://").nth(1).unwrap_or(origin);
            let text = format!("{host} — {what}: {}", if *allowed { "allowed" } else { "blocked" });
            let l = label(mtm, &text, &font(12.0, false, false), &rgb(0xE3E7ED, 1.0));
            l.setFrame(rect(8.0, i as f64 * row_h + 5.0, w - 90.0, 16.0));
            self.list.addSubview(&l);
            let b = unsafe { NSButton::buttonWithTitle_target_action(ns_string!("Remove"), Some(target), Some(sel!(settingChanged:)), mtm) };
            b.setTag(FORGET + i as isize);
            b.setControlSize(NSControlSize::Small);
            b.setFrame(rect(w - 78.0, i as f64 * row_h + 1.0, 72.0, 22.0));
            self.list.addSubview(&b);
        }
        *self.rows.borrow_mut() = entries.into_iter().map(|e| (e.0, e.1)).collect();
    }

    pub fn tabs_vertical(&self) -> bool {
        self.tabs.selectedSegment() == 1
    }

    pub fn sidebar_open(&self) -> bool {
        on(&self.sidebar)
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
