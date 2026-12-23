//! Web extensions: adding, loading and removing them, and their panel.

use super::*;
use std::collections::{BTreeSet, HashSet};

/// One extension the user added, in `extensions/extensions.json`.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ExtItem {
    /// An installed Safari extension (.appex) rather than a folder.
    pub(super) safari: bool,
    pub(super) path: String,
    pub(super) enabled: bool,
    /// Where its pages live: webkit-extension://<host>. Its database is kept
    /// under this address, so it must not change; it is random, so websites
    /// cannot recognise anyone by it.
    #[serde(default = "new_host")]
    pub(super) host: String,
    /// What it calls itself, for when it is switched off.
    #[serde(default)]
    pub(super) name: String,
    /// The name WebKit keeps its storage under, so it must not change
    /// either. Empty when added by a Dim that went by the folder's name.
    #[serde(default)]
    pub(super) id: String,
    /// What the user agreed to. Missing when added by a Dim that did not
    /// write it down: that counts as what the extension asks for now.
    #[serde(default)]
    pub(super) agreed: Option<Access>,
    /// More that it asked for since, and the user said no to.
    #[serde(default)]
    pub(super) refused: Access,
}

impl ExtItem {
    fn new(path: &str, safari: bool) -> Self {
        ExtItem { safari, path: path.to_string(), enabled: true, host: new_host(), name: String::new(), id: String::new(), agreed: None, refused: Access::default() }
    }
}

/// What an extension can get at: WebKit's names for permissions, and
/// patterns of addresses.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Access {
    permissions: BTreeSet<String>,
    sites: BTreeSet<String>,
}

/// The host in an address pattern, "*" for any.
fn pattern_host(pattern: &str) -> &str {
    if pattern == "<all_urls>" {
        return "*";
    }
    pattern.split_once("://").map_or(pattern, |p| p.1).split('/').next().unwrap_or("")
}

impl Access {
    /// Everything the extension's manifest asks for.
    fn of(ext: &WKWebExtension) -> Self {
        unsafe {
            Access {
                permissions: ext.requestedPermissions().iter().map(|p| p.to_string()).collect(),
                sites: ext.allRequestedMatchPatterns().iter().map(|p| p.string().to_string()).collect(),
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.permissions.is_empty() && self.sites.is_empty()
    }

    fn covers_site(&self, pattern: &str) -> bool {
        self.sites.contains(pattern) || self.sites.contains("<all_urls>")
    }

    /// What of this goes beyond `agreed`.
    fn beyond(&self, agreed: &Access) -> Access {
        Access {
            permissions: self.permissions.difference(&agreed.permissions).cloned().collect(),
            sites: self.sites.iter().filter(|p| !agreed.covers_site(p)).cloned().collect(),
        }
    }

    fn add(&mut self, more: Access) {
        self.permissions.extend(more.permissions);
        self.sites.extend(more.sites);
    }

    /// In plain words, for a dialog.
    fn describe(&self) -> String {
        let mut hosts: Vec<&str> = self.sites.iter().map(|p| pattern_host(p)).collect();
        hosts.sort();
        hosts.dedup();
        let mut lines = Vec::new();
        if hosts.contains(&"*") {
            lines.push("Read and change pages on all websites".to_string());
        } else if !hosts.is_empty() {
            let more = hosts.len().saturating_sub(6);
            hosts.truncate(6);
            lines.push(format!("Read and change pages on: {}{}", hosts.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }));
        }
        if !self.permissions.is_empty() {
            let names: Vec<&str> = self.permissions.iter().map(String::as_str).collect();
            lines.push(format!("{}{}", if lines.is_empty() { "Use: " } else { "Also: " }, names.join(", ")));
        }
        lines.join("\n\n")
    }

    /// Give a running extension this much, of what it asks for.
    fn grant(&self, ctx: &WKWebExtensionContext) {
        unsafe {
            let ext = ctx.webExtension();
            for p in ext.requestedPermissions().iter().filter(|p| self.permissions.contains(&p.to_string())) {
                ctx.setPermissionStatus_forPermission(WKWebExtensionContextPermissionStatus::GrantedExplicitly, &p);
            }
            for m in ext.allRequestedMatchPatterns().iter().filter(|m| self.covers_site(&m.string().to_string())) {
                ctx.setPermissionStatus_forMatchPattern(WKWebExtensionContextPermissionStatus::GrantedExplicitly, &m);
            }
        }
    }
}

/// Name the storage of extensions that have no name for it yet. Earlier
/// Dims went by the folder's name, so those keep it; of two folders called
/// the same, the first that was running has the data. New ones, which come
/// with `fresh`, get a name of their own.
fn name_stores(items: &mut [ExtItem], fresh: bool) {
    let mut taken: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    for on in [true, false] {
        for item in items.iter_mut().filter(|i| i.id.is_empty() && i.enabled == on) {
            let old = format!("dim-{}", stem(&item.path));
            // There is only ever one of Dim's 1Password, under one name.
            let keep = (!fresh || is_bridge(&item.path)) && !taken.contains(&old);
            item.id = if keep { old } else { format!("dim-{}", item.host) };
            taken.insert(item.id.clone());
        }
    }
}

fn stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

pub(super) fn new_host() -> String {
    NSUUID::new().UUIDString().to_string().to_lowercase()
}

/// Is this the one folder that Dim itself downloads 1Password to?
pub(super) fn is_bridge(path: &str) -> bool {
    std::path::Path::new(path) == crate::bridge::home()
}

pub(super) fn is_1password(path: &str) -> bool {
    is_bridge(path) || path.ends_with("/1Password.appex")
}

/// A popover holding `panel`, without the arrow, which could not be colored
/// like the rest.
pub(super) fn panel_popover(mtm: MainThreadMarker, panel: &DimView) -> Retained<NSPopover> {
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
pub(super) struct ExtPanel {
    pub(super) popover: Retained<NSPopover>,
    pub(super) title: Retained<NSTextField>,
    pub(super) scroll: Retained<NSScrollView>,
    pub(super) list: Retained<DimView>,
    /// What can be clicked, to light it up under the pointer.
    pub(super) parts: RefCell<Vec<Retained<DimView>>>,
    /// The words of each row, for tests.
    pub(super) said: RefCell<Vec<String>>,
}

pub(super) const EXT_W: f64 = 320.0;
pub(super) const EXT_ROW_H: f64 = 44.0;
pub(super) const EXT_ADD_H: f64 = 30.0;

impl ExtPanel {
    pub(super) fn new(mtm: MainThreadMarker, card: &NSView) -> Self {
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

impl App {
    /// Keep the extension-facing window in step with the tab list.
    pub(super) fn sync_ext(&self) {
        self.w.ext_win.sync(self.w.tabs.iter().map(|t| t.ext.clone()).collect(), self.w.active.min(self.w.tabs.len().saturating_sub(1)));
    }

    /// Start every enabled extension from `extensions.json`.
    pub(super) fn load_extensions(&mut self) {
        let dir = self.data_dir.join("extensions");
        let file = dir.join("extensions.json");
        self.ext_items = match store::load::<Vec<ExtItem>>(&file) {
            Some(items) => items,
            None => {
                // First run with this file: adopt what earlier builds loaded
                // (folders in extensions/, paths in safari.txt).
                let mut items = Vec::new();
                for line in std::fs::read_to_string(dir.join("safari.txt")).unwrap_or_default().lines() {
                    let path = line.trim();
                    if !path.is_empty() && !path.starts_with('#') {
                        items.push(ExtItem::new(path, true));
                    }
                }
                for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    if entry.path().join("manifest.json").is_file() {
                        items.push(ExtItem::new(&entry.path().to_string_lossy(), false));
                    }
                }
                items
            }
        };
        name_stores(&mut self.ext_items, false);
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

    pub(super) fn save_ext_items(&self) {
        store::save(self.data_dir.join("extensions").join("extensions.json"), self.ext_items.clone());
    }

    /// Read an extension from disk. `ask` means the user is adding it now
    /// and must agree to what it can access.
    pub(super) fn parse_extension(&self, path: &str, safari: bool, ask: bool) {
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

    pub(super) fn extension_read(&mut self, path: String, safari: bool, ask: bool, result: Result<Retained<WKWebExtension>, String>) {
        if ask {
            let Ok(ext) = &result else {
                self.set_notice("that extension could not be read");
                return;
            };
            if self.ext_items.iter().any(|i| i.path == path) {
                return;
            }
            let name = unsafe { ext.displayName() }.map(|s| s.to_string()).unwrap_or_else(|| "this extension".into());
            let access = Access::of(ext);
            let agreed = self.test || {
                let what = Some(access.describe()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Nothing on websites, and nothing else special".into());
                let alert = NSAlert::new(self.mtm);
                alert.setMessageText(&ns(&format!("Add “{name}”?")));
                alert.setInformativeText(&ns(&format!("It will be able to:\n\n{}", what)));
                alert.addButtonWithTitle(ns_string!("Add Extension"));
                alert.addButtonWithTitle(ns_string!("Cancel"));
                alert.runModal() == NSAlertFirstButtonReturn
            };
            if !agreed {
                return;
            }
            self.only_one_1password(&path);
            self.ext_items.push(ExtItem { agreed: Some(access), ..ExtItem::new(&path, safari) });
            name_stores(&mut self.ext_items, true);
            self.save_ext_items();
            if is_bridge(&path) && !self.test {
                let alert = NSAlert::new(self.mtm);
                alert.setMessageText(ns_string!("One more step, in the 1Password app"));
                alert.setInformativeText(ns_string!("Open 1Password and choose Settings > Browser > Add Browser, then pick Dim from Applications. Quit 1Password and open it again.\n\nDim can then use everything in 1Password while it is unlocked. You can take that back on the same page."));
                alert.runModal();
            }
        }
        self.extension_parsed(stem(&path), path, result);
        self.rebuild_ext_menu();
    }

    /// 1Password's two extensions would both fill in the same fields: before
    /// one starts, switch the other off.
    pub(super) fn only_one_1password(&mut self, path: &str) {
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
    pub(super) fn bridge_offer(&self) -> bool {
        self.bridge && !self.ext_items.iter().any(|i| is_bridge(&i.path))
    }

    /// An update of 1Password's extension that does not start is undone.
    pub(super) fn bridge_ran(&mut self, ready: bool) {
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
    pub(super) fn keep_extension_data(&self) {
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
    pub(super) fn unload_extension(&mut self, path: &str) {
        // A popup still fading out when its extension goes away crashes
        // WebKit: shut it first, without the animation.
        if let Some(action) = self.ext_popup.take()
            && let Some(popover) = unsafe { action.popupPopover() } {
                popover.setAnimates(false);
                popover.close();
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
        crate::dialogs::forget(Retained::as_ptr(&ctx) as usize);
        crate::host::close_all(&ctx);
        crate::host::distrust(&ctx);
        if let Err(e) = unsafe { self.ext_controller.unloadExtensionContext_error(&ctx) } {
            eprintln!("dim: extension did not stop: {}", e.localizedDescription());
        }
    }

    /// Delete what a removed extension stored, which WebKit files under `id`.
    fn forget_extension(&self, id: String) {
        let controller = self.ext_controller.clone();
        let types = unsafe { WKWebExtensionController::allExtensionDataTypes(self.mtm) };
        let types2 = types.clone();
        let found = RcBlock::new(move |records: std::ptr::NonNull<NSArray<WKWebExtensionDataRecord>>| {
            let its: Vec<_> = unsafe { records.as_ref() }.iter().filter(|r| unsafe { r.uniqueIdentifier() }.to_string() == id).collect();
            let done = RcBlock::new(|| {});
            unsafe { controller.removeDataOfTypes_fromDataRecords_completionHandler(&types2, &NSArray::from_retained_slice(&its), &done) };
        });
        unsafe { self.ext_controller.fetchDataRecordsOfTypes_completionHandler(&types, &found) };
    }

    pub(super) fn ext_name(&self, path: &str) -> String {
        let loaded = self.ext_paths.iter().position(|p| p == path).map(|i| self.extensions[i].0.clone());
        let known = || self.ext_items.iter().find(|i| i.path == path).map(|i| i.name.clone()).filter(|n| !n.is_empty());
        loaded.or_else(known).unwrap_or_else(|| stem(path))
    }

    /// The ways to add an extension: what each is called, and its menu tag.
    pub(super) fn ext_offers(&self) -> Vec<(String, isize)> {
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

    pub(super) fn toggle_ext_panel(&mut self) {
        let popover = self.w.ext_panel.popover.clone();
        if popover.isShown() {
            return popover.close();
        }
        self.fill_ext_panel();
        self.open_panel(&popover, &self.w.ext_all.0, EXT_W);
    }

    pub(super) fn refresh_ext_panel(&self) {
        if self.w.ext_panel.popover.isShown() {
            self.fill_ext_panel();
        }
    }

    pub(super) fn fill_ext_panel(&self) {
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
            switch.set_on(item.enabled);
            switch.setAccessibilityLabel(Some(&ns(&name)));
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
            remove.setAccessibilityLabel(Some(&ns(&format!("Remove {name}"))));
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

    pub(super) fn rebuild_ext_menu(&self) {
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
    pub(super) fn sync_settings_extensions(&self) {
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

    pub(super) fn ext_menu_action(&mut self, tag: isize) {
        let (i, code) = ((tag >> 8) as usize, tag & 0xFF);
        match code {
            1 => {
                let Some(item) = self.ext_items.get_mut(i) else { return };
                item.enabled = !item.enabled;
                // Switched on again: a good moment to ask once more.
                item.refused = Access::default();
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
                let Some(item) = self.ext_items.get(i) else { return };
                let title = format!("Remove “{}”?", self.ext_name(&item.path));
                if self.confirm(&title, "What it saved in Dim is deleted too, so you would have to set it up again.", "Remove") {
                    let item = self.ext_items.remove(i);
                    self.save_ext_items();
                    self.unload_extension(&item.path);
                    self.forget_extension(item.id);
                    self.rebuild_ext_menu();
                }
            }
            3 => {
                let panel = NSOpenPanel::openPanel(self.mtm);
                panel.setCanChooseDirectories(true);
                panel.setCanChooseFiles(false);
                panel.setMessage(Some(ns_string!("Choose the folder that contains the extension’s manifest.json")));
                if panel.runModal() == NSModalResponseOK
                    && let Some(path) = panel.URL().and_then(|u| u.path()) {
                        self.parse_extension(&path.to_string(), false, true);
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

    pub(super) fn extension_parsed(&mut self, name: String, path: String, result: Result<Retained<WKWebExtension>, String>) {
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
        // Removed again while it was being read.
        let Some(item) = self.ext_items.iter_mut().find(|i| i.path == path) else { return };
        let wanted = Access::of(&ext);
        let agreed = item.agreed.get_or_insert_with(|| wanted.clone()).clone();
        let more = wanted.beyond(&agreed);
        let ask = !more.is_empty() && item.refused != more;
        let (id, host) = (item.id.clone(), item.host.clone());
        self.save_ext_items();
        self.keep_extension_data();
        unsafe {
            let ctx = WKWebExtensionContext::contextForExtension(&ext);
            // A stable id keeps the extension's storage across launches.
            ctx.setUniqueIdentifier(&ns(&id));
            if let Some(url) = NSURL::URLWithString(&ns(&format!("webkit-extension://{host}"))) {
                ctx.setBaseURL(&url);
            }
            ctx.setInspectable(true);
            // A throwaway profile counts as private browsing to WebKit.
            ctx.setHasAccessToPrivateData(self.ephemeral);
            agreed.grant(&ctx);
            if is_bridge(&path) && crate::bridge::made_here() {
                crate::host::trust(&ctx);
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
        if ask {
            self.ask_for_more(index, more);
        }
    }

    /// Extension `i`, already running with what the user agreed to, now
    /// asks for more. It goes without until they say yes.
    fn ask_for_more(&self, i: usize, more: Access) {
        let ((name, ctx), path) = (&self.extensions[i], self.ext_paths[i].clone());
        let q = crate::dialogs::Question {
            title: format!("“{name}” asks for more than before"),
            text: format!("It was updated and would now also be able to:\n\n{}", more.describe()),
            buttons: &["Allow", "Not Now"],
            field: None,
            mute: false,
        };
        let key = Retained::as_ptr(ctx) as usize;
        crate::dialogs::ask(self.mtm, key, "", Some(self.w.window.clone()), q, move |a| {
            dispatch(Event::ExtAnswer { path: path.clone(), more, yes: a.button == 0 });
        });
    }

    /// The user answered that question.
    pub(super) fn ext_answer(&mut self, path: &str, more: Access, yes: bool) {
        // Gone or switched off since: that is no answer, so ask again later.
        let Some(running) = self.ext_paths.iter().position(|p| p == path) else { return };
        let Some(item) = self.ext_items.iter_mut().find(|i| i.path == path) else { return };
        if yes {
            more.grant(&self.extensions[running].1);
            item.agreed.get_or_insert_default().add(more);
        } else {
            item.refused = more;
        }
        self.save_ext_items();
    }

    /// Give the current window a status-line button for extension `i`.
    pub(super) fn add_ext_button(&mut self, i: usize) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(json: &str) -> Vec<ExtItem> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn extensions_added_before_keep_their_storage() {
        // As the last Dim without names wrote it.
        let mut old = items(r#"[
            {"safari":false,"path":"/a/dist","enabled":false,"host":"h1","name":"One"},
            {"safari":false,"path":"/b/dist","enabled":true,"host":"h2","name":"Two"},
            {"safari":true,"path":"/Applications/1Password for Safari.app/Contents/PlugIns/1Password.appex","enabled":true,"host":"h3","name":"1Password"},
            {"safari":false,"path":"/c/v1.2","enabled":true}]"#);
        name_stores(&mut old, false);
        let ids: Vec<&str> = old.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["dim-h1", "dim-dist", "dim-1Password", "dim-v1"]);
        // Written down and read again, nothing changes.
        let mut again = items(&serde_json::to_string(&old).unwrap());
        name_stores(&mut again, false);
        assert_eq!(again.iter().map(|i| &i.id).collect::<Vec<_>>(), old.iter().map(|i| &i.id).collect::<Vec<_>>());
        // One added now never gets the storage of another.
        again.push(ExtItem::new("/d/dist", false));
        name_stores(&mut again, true);
        assert_eq!(again[4].id, format!("dim-{}", again[4].host));
    }

    #[test]
    fn one_password_keeps_its_storage_when_added_again() {
        let home = crate::bridge::home();
        let mut all = vec![ExtItem::new("/elsewhere/extensions/1password-app", false), ExtItem::new(&home.to_string_lossy(), false)];
        assert!(!is_bridge(&all[0].path) && is_bridge(&all[1].path));
        name_stores(&mut all, true);
        assert_eq!(all[1].id, "dim-1password-app");
        assert_ne!(all[0].id, all[1].id);
    }

    fn access(permissions: &[&str], sites: &[&str]) -> Access {
        Access { permissions: permissions.iter().map(|s| s.to_string()).collect(), sites: sites.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn only_what_is_new_is_asked_for() {
        let agreed = access(&["tabs"], &["*://*.a.example/*"]);
        let wanted = access(&["tabs", "cookies"], &["*://*.a.example/*", "https://b.example/*"]);
        let more = wanted.beyond(&agreed);
        assert_eq!(more, access(&["cookies"], &["https://b.example/*"]));
        assert_eq!(more.describe(), "Read and change pages on: b.example\n\nAlso: cookies");
        assert!(agreed.beyond(&wanted).is_empty());
        let mut all = access(&[], &["<all_urls>"]);
        assert!(access(&[], &["https://b.example/*"]).beyond(&all).is_empty());
        assert_eq!(all.beyond(&agreed).describe(), "Read and change pages on all websites");
        all.add(access(&["tabs"], &[]));
        assert!(access(&["tabs"], &["https://x/*"]).beyond(&all).is_empty());
    }
}
