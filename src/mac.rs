//! macOS glue: CEF needs an NSApplication that implements its protocols, and
//! we want a real menu bar so ⌘C/⌘V/⌘Q work everywhere.

use crate::{
    commands::{Command, PaletteMode},
    ui::Action,
};
use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, extern_methods, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, Sel},
    sel,
};
use objc2_app_kit::{
    NSApp, NSApplication, NSEvent, NSEventModifierFlags, NSMenu, NSMenuItem, NSPasteboard, NSPasteboardTypeString,
};
use objc2_foundation::NSString;
use std::cell::Cell;

#[derive(Default)]
pub struct DimApplicationIvars {
    handling_send_event: Cell<Bool>,
}

define_class!(
    #[unsafe(super(NSApplication))]
    #[ivars = DimApplicationIvars]
    pub struct DimApplication;

    impl DimApplication {
        #[unsafe(method(sendEvent:))]
        unsafe fn send_event(&self, event: &NSEvent) {
            let was = self.ivars().handling_send_event.get();
            if !was.as_bool() {
                self.ivars().handling_send_event.set(Bool::YES);
            }
            let _: () = msg_send![super(self), sendEvent: event];
            if !was.as_bool() {
                self.ivars().handling_send_event.set(Bool::NO);
            }
        }

        /// Chromium must leave the run loop in an orderly way, so route ⌘Q /
        /// Dock "Quit" through Dim's own shutdown instead of exit().
        #[unsafe(method(terminate:))]
        unsafe fn terminate(&self, _sender: Option<&AnyObject>) {
            crate::ui::dispatch_later(Action::Quit);
        }
    }

    unsafe impl CrAppControlProtocol for DimApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn _set_handling_send_event(&self, handling_send_event: Bool) {
            self.ivars().handling_send_event.set(handling_send_event);
        }
    }

    unsafe impl CrAppProtocol for DimApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn _is_handling_send_event(&self) -> Bool {
            self.ivars().handling_send_event.get()
        }
    }

    unsafe impl CefAppProtocol for DimApplication {}
);

impl DimApplication {
    extern_methods! {
        #[unsafe(method(sharedApplication))]
        fn shared_application() -> Retained<Self>;
    }
}

/// Must run before anything touches NSApp.
pub fn setup_application() {
    // Overlay scrollbars for Dim only: no permanent track beside the page,
    // just a thin thumb while scrolling — whatever the system-wide setting
    // (or a connected mouse) says. Must be set before AppKit/Chromium read it.
    let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
    unsafe {
        defaults.setObject_forKey(Some(&NSString::from_str("WhenScrolling")), &NSString::from_str("AppleShowScrollBars"));
    }
    let _ = DimApplication::shared_application();
    let mtm = MainThreadMarker::new().expect("not on main thread");
    assert!(NSApp(mtm).isKindOfClass(DimApplication::class()));
}

fn item(mtm: MainThreadMarker, title: &str, action: Sel, key: &str, mods: NSEventModifierFlags) -> Retained<NSMenuItem> {
    let i = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    if !key.is_empty() {
        i.setKeyEquivalentModifierMask(mods);
    }
    i
}

fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str, items: Vec<Retained<NSMenuItem>>) {
    let holder = NSMenuItem::new(mtm);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    for i in &items {
        menu.addItem(i);
    }
    holder.setSubmenu(Some(&menu));
    bar.addItem(&holder);
}

define_class!(
    /// Receives clicks on Dim's own menu items and runs the command.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(runCommand:))]
        fn run_command(&self, sender: &NSMenuItem) {
            let cmd = MENU_COMMANDS.with(|m| m.borrow().get(sender.tag() as usize).copied());
            if let Some(cmd) = cmd {
                crate::ui::shortcut_command(cmd);
            }
        }
    }
);

thread_local! {
    static MENU_COMMANDS: std::cell::RefCell<Vec<Command>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Menu items only hold their target weakly.
    static MENU_TARGET: std::cell::RefCell<Option<Retained<MenuTarget>>> = const { std::cell::RefCell::new(None) };
}

/// Native menu bar: every Dim command with its shortcut (discoverable, and
/// a fallback path for keys). Edit items use standard selectors so they
/// reach whichever view (page or palette) has focus.
pub fn setup_menu() {
    use Command as C;
    use PaletteMode as P;
    let mtm = MainThreadMarker::new().expect("not on main thread");
    let target: Retained<MenuTarget> = unsafe { msg_send![MenuTarget::alloc(mtm), init] };
    let cmd_ = NSEventModifierFlags::Command;
    let shift = NSEventModifierFlags::Shift;
    let opt = NSEventModifierFlags::Option;
    let ctrl = NSEventModifierFlags::Control;
    let none = NSEventModifierFlags::empty();

    let cmd_item = |title: &str, c: Command, key: &str, mods: NSEventModifierFlags| {
        let i = item(mtm, title, sel!(runCommand:), key, mods);
        let tag = MENU_COMMANDS.with(|m| {
            let mut m = m.borrow_mut();
            m.push(c);
            m.len() - 1
        });
        i.setTag(tag as isize);
        unsafe { i.setTarget(Some(&target)) };
        i
    };
    let sep = || NSMenuItem::separatorItem(mtm);

    let bar = NSMenu::new(mtm);
    submenu(mtm, &bar, "Dim", vec![
        item(mtm, "About Dim", sel!(orderFrontStandardAboutPanel:), "", none),
        sep(),
        cmd_item("Check for Updates…", C::CheckForUpdates, "", none),
        cmd_item("Settings…", C::OpenSettings, ",", cmd_),
        sep(),
        item(mtm, "Hide Dim", sel!(hide:), "h", cmd_),
        item(mtm, "Hide Others", sel!(hideOtherApplications:), "h", cmd_ | opt),
        item(mtm, "Show All", sel!(unhideAllApplications:), "", none),
        sep(),
        item(mtm, "Quit Dim", sel!(terminate:), "q", cmd_),
    ]);
    submenu(mtm, &bar, "File", vec![
        cmd_item("New Tab", C::Palette(P::NewTab), "t", cmd_),
        cmd_item("Open Location…", C::Palette(P::Navigate), "l", cmd_),
        cmd_item("Command Palette…", C::Palette(P::All), "k", cmd_),
        sep(),
        cmd_item("Close Tab", C::CloseTab, "w", cmd_),
        cmd_item("Reopen Closed Tab", C::ReopenClosedTab, "t", cmd_ | shift),
        cmd_item("Duplicate Tab", C::DuplicateTab, "", none),
        sep(),
        cmd_item("Print…", C::Print, "p", cmd_),
    ]);
    submenu(mtm, &bar, "Edit", vec![
        item(mtm, "Undo", sel!(undo:), "z", cmd_),
        item(mtm, "Redo", sel!(redo:), "z", cmd_ | shift),
        sep(),
        item(mtm, "Cut", sel!(cut:), "x", cmd_),
        item(mtm, "Copy", sel!(copy:), "c", cmd_),
        item(mtm, "Paste", sel!(paste:), "v", cmd_),
        item(mtm, "Select All", sel!(selectAll:), "a", cmd_),
        sep(),
        cmd_item("Find…", C::Palette(P::Find), "f", cmd_),
        cmd_item("Copy URL", C::CopyUrl, "c", cmd_ | shift),
        cmd_item("Copy as Markdown Link", C::CopyMarkdownLink, "c", cmd_ | shift | opt),
    ]);
    submenu(mtm, &bar, "View", vec![
        cmd_item("Reload", C::Reload, "r", cmd_),
        cmd_item("Hard Reload", C::HardReload, "r", cmd_ | shift),
        cmd_item("Stop", C::Stop, ".", cmd_),
        sep(),
        cmd_item("Zoom In", C::ZoomIn, "=", cmd_),
        cmd_item("Zoom Out", C::ZoomOut, "-", cmd_),
        cmd_item("Actual Size", C::ZoomReset, "0", cmd_),
        sep(),
        cmd_item("Toggle Sidebar", C::ToggleSidebar, "s", cmd_ | shift),
        cmd_item("Tabs in Sidebar / Top Bar", C::ToggleVerticalTabs, "", none),
        sep(),
        cmd_item("Developer Tools", C::DevTools, "i", cmd_ | opt),
        cmd_item("View Source", C::ViewSource, "u", cmd_ | opt),
        cmd_item("Toggle HTTP Cache", C::ToggleCache, "", none),
        cmd_item("Clear Site Data", C::ClearSiteData, "", none),
    ]);
    submenu(mtm, &bar, "History", vec![
        cmd_item("Back", C::Back, "[", cmd_),
        cmd_item("Forward", C::Forward, "]", cmd_),
        sep(),
        cmd_item("Bookmark This Page", C::ToggleBookmark, "d", cmd_),
        cmd_item("Show Downloads Folder", C::ShowDownloads, "l", cmd_ | opt),
        cmd_item("Clear Browsing History", C::ClearHistory, "", none),
    ]);
    submenu(mtm, &bar, "Tab", vec![
        cmd_item("Next Tab", C::NextTab, "\t", ctrl),
        cmd_item("Previous Tab", C::PrevTab, "\t", ctrl | shift),
        cmd_item("Move Tab Left", C::MoveTabLeft, "", none),
        cmd_item("Move Tab Right", C::MoveTabRight, "", none),
        sep(),
        cmd_item("Close Other Tabs", C::CloseOtherTabs, "", none),
        cmd_item("Close Tabs to the Right", C::CloseTabsToRight, "", none),
        cmd_item("Sleep Other Tabs", C::SleepOtherTabs, "", none),
    ]);
    submenu(mtm, &bar, "Window", vec![
        item(mtm, "Minimize", sel!(performMiniaturize:), "m", cmd_),
        item(mtm, "Zoom", sel!(performZoom:), "", none),
        item(mtm, "Enter Full Screen", sel!(toggleFullScreen:), "f", cmd_ | ctrl),
    ]);
    NSApp(mtm).setMainMenu(Some(&bar));
    MENU_TARGET.with(|t| *t.borrow_mut() = Some(target));
}

pub fn set_clipboard(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let s = NSString::from_str(text);
    unsafe {
        pb.setString_forType(&s, NSPasteboardTypeString);
    }
}
