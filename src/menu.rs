//! The native menu bar. Every shortcut lives here as a menu key equivalent,
//! which is the path macOS handles fastest and most reliably.

use crate::app::pick;
use crate::commands::{Command, PaletteMode};
use crate::handler::Handler;
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::*;
use objc2_foundation::*;

const CMD: usize = 1;
const SHIFT: usize = 2;
const ALT: usize = 4;
const CTRL: usize = 8;

/// (menu, title, key, modifiers, command). An empty title is a separator.
const ITEMS: &[(&str, &str, &str, usize, Option<Command>)] = &[
    ("File", "New Tab", "t", CMD, Some(Command::Palette(PaletteMode::NewTab))),
    ("File", "Open Location…", "l", CMD, Some(Command::Palette(PaletteMode::Navigate))),
    ("File", "Command Palette…", "k", CMD, Some(Command::Palette(PaletteMode::All))),
    ("File", "Command Palette", "p", CMD | SHIFT, Some(Command::Palette(PaletteMode::All))),
    ("File", "", "", 0, None),
    ("File", "Close Tab", "w", CMD, Some(Command::CloseTab)),
    ("File", "Reopen Closed Tab or Window", "t", CMD | SHIFT, Some(Command::ReopenClosedTab)),
    ("File", "Duplicate Tab", "", 0, Some(Command::DuplicateTab)),
    ("File", "", "", 0, None),
    ("File", "Show Downloads Folder", "l", CMD | ALT, Some(Command::ShowDownloads)),
    ("File", "Print…", "p", CMD, Some(Command::Print)),
    ("View", "Reload", "r", CMD, Some(Command::Reload)),
    ("View", "Hard Reload", "r", CMD | SHIFT, Some(Command::HardReload)),
    ("View", "Stop", ".", CMD, Some(Command::Stop)),
    ("View", "Open Blocked Pop-up", "", 0, Some(Command::OpenBlockedPopup)),
    ("View", "", "", 0, None),
    ("View", "Zoom In", "=", CMD, Some(Command::ZoomIn)),
    ("View", "Zoom Out", "-", CMD, Some(Command::ZoomOut)),
    ("View", "Actual Size", "0", CMD, Some(Command::ZoomReset)),
    ("View", "", "", 0, None),
    ("View", "Toggle Sidebar", "s", CMD | SHIFT, Some(Command::ToggleSidebar)),
    ("View", "Tabs in Sidebar / Top Bar", "", 0, Some(Command::ToggleVerticalTabs)),
    ("View", "", "", 0, None),
    ("View", "Find in Page…", "f", CMD, Some(Command::Palette(PaletteMode::Find))),
    ("View", "Developer Tools", "i", CMD | ALT, Some(Command::DevTools)),
    ("History", "Back", "[", CMD, Some(Command::Back)),
    ("History", "Forward", "]", CMD, Some(Command::Forward)),
    ("History", "", "", 0, None),
    ("History", "Show History", "y", CMD, Some(Command::ShowHistory)),
    ("History", "", "", 0, None),
    ("History", "Clear Browsing History", "", 0, Some(Command::ClearHistory)),
    ("History", "Clear This Site’s Data", "", 0, Some(Command::ClearSiteData)),
    ("History", "Clear All Website Data…", "", 0, Some(Command::ClearAllSiteData)),
    ("Tab", "Next Tab", "\t", CTRL, Some(Command::NextTab)),
    ("Tab", "Previous Tab", "\t", CTRL | SHIFT, Some(Command::PrevTab)),
    ("Tab", "Move Tab Left", "", 0, Some(Command::MoveTabLeft)),
    ("Tab", "Move Tab Right", "", 0, Some(Command::MoveTabRight)),
    ("Tab", "Close Other Tabs", "", 0, Some(Command::CloseOtherTabs)),
    ("Tab", "Split View", "d", CMD | SHIFT, Some(Command::SplitView)),
    ("Tab", "Mute or Unmute Tab", "", 0, Some(Command::ToggleMute)),
    ("Tab", "", "", 0, None),
    ("Tab", "Tab 1", "1", CMD, Some(Command::SelectTab(0))),
    ("Tab", "Tab 2", "2", CMD, Some(Command::SelectTab(1))),
    ("Tab", "Tab 3", "3", CMD, Some(Command::SelectTab(2))),
    ("Tab", "Tab 4", "4", CMD, Some(Command::SelectTab(3))),
    ("Tab", "Tab 5", "5", CMD, Some(Command::SelectTab(4))),
    ("Tab", "Tab 6", "6", CMD, Some(Command::SelectTab(5))),
    ("Tab", "Tab 7", "7", CMD, Some(Command::SelectTab(6))),
    ("Tab", "Tab 8", "8", CMD, Some(Command::SelectTab(7))),
    ("Tab", "Last Tab", "9", CMD, Some(Command::SelectLastTab)),
    ("Tab", "", "", 0, None),
    ("Tab", "Copy URL", "c", CMD | SHIFT, Some(Command::CopyUrl)),
    ("Tab", "Copy as Markdown Link", "c", CMD | SHIFT | ALT, Some(Command::CopyMarkdownLink)),
    // Shown in the Dim menu instead (see `install`).
    ("", "Check for Updates…", "", 0, Some(Command::CheckForUpdates)),
    ("", "Settings…", ",", CMD, Some(Command::OpenSettings)),
];

pub fn command_for(tag: isize) -> Option<Command> {
    ITEMS.get(usize::try_from(tag).ok()?)?.4
}

fn flags(mods: usize) -> NSEventModifierFlags {
    let mut f = NSEventModifierFlags::empty();
    if mods & CMD != 0 {
        f |= NSEventModifierFlags::Command;
    }
    if mods & SHIFT != 0 {
        f |= NSEventModifierFlags::Shift;
    }
    if mods & ALT != 0 {
        f |= NSEventModifierFlags::Option;
    }
    if mods & CTRL != 0 {
        f |= NSEventModifierFlags::Control;
    }
    f
}

fn item(mtm: MainThreadMarker, title: &str, action: Option<Sel>, key: &str, mods: usize) -> Retained<NSMenuItem> {
    let it = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    it.setKeyEquivalentModifierMask(flags(mods));
    it
}

fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str) -> Retained<NSMenu> {
    let holder = item(mtm, title, None, "", 0);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    holder.setSubmenu(Some(&menu));
    bar.addItem(&holder);
    menu
}

/// Builds the menu bar. Returns the Extensions menu, which the app fills.
pub fn install(mtm: MainThreadMarker, app: &NSApplication, handler: &Handler) -> Retained<NSMenu> {
    let bar = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!(""));

    let dim = submenu(mtm, &bar, "Dim");
    let default = item(mtm, "Make Dim the Default Browser…", Some(sel!(makeDefault:)), "", 0);
    unsafe { default.setTarget(Some(handler)) };
    dim.addItem(&default);
    dim.addItem(&NSMenuItem::separatorItem(mtm));
    // Commands that belong in the app menu, as on every Mac app.
    for (title, key, mods, command) in [("Check for Updates…", "", 0, Command::CheckForUpdates), ("Settings…", ",", CMD, Command::OpenSettings)] {
        let it = item(mtm, title, Some(sel!(menu:)), key, mods);
        unsafe { it.setTarget(Some(handler)) };
        it.setTag(ITEMS.iter().position(|i| i.4 == Some(command)).map(|i| i as isize).unwrap_or(-1));
        dim.addItem(&it);
        dim.addItem(&NSMenuItem::separatorItem(mtm));
    }
    dim.addItem(&item(mtm, "Hide Dim", Some(sel!(hide:)), "h", CMD));
    dim.addItem(&item(mtm, "Hide Others", Some(sel!(hideOtherApplications:)), "h", CMD | ALT));
    dim.addItem(&NSMenuItem::separatorItem(mtm));
    dim.addItem(&item(mtm, "Quit Dim", Some(sel!(terminate:)), "q", CMD));

    let mut current: Option<(&str, Retained<NSMenu>)> = None;
    for (i, (menu, title, key, mods, _)) in ITEMS.iter().enumerate() {
        if menu.is_empty() {
            continue;
        }
        if current.as_ref().map(|c| c.0) != Some(*menu) {
            // Edit sits between File and View, as on every Mac app.
            if *menu == "View" {
                let edit = submenu(mtm, &bar, "Edit");
                edit.addItem(&item(mtm, "Undo", Some(sel!(undo:)), "z", CMD));
                edit.addItem(&item(mtm, "Redo", Some(sel!(redo:)), "z", CMD | SHIFT));
                edit.addItem(&NSMenuItem::separatorItem(mtm));
                edit.addItem(&item(mtm, "Cut", Some(sel!(cut:)), "x", CMD));
                edit.addItem(&item(mtm, "Copy", Some(sel!(copy:)), "c", CMD));
                edit.addItem(&item(mtm, "Paste", Some(sel!(paste:)), "v", CMD));
                edit.addItem(&item(mtm, "Select All", Some(sel!(selectAll:)), "a", CMD));
            }
            current = Some((*menu, submenu(mtm, &bar, menu)));
        }
        let Some((_, target)) = &current else { continue };
        if *menu == "File" && *title == "New Tab" {
            for (label, key, mods, tag) in [("New Window", "n", CMD, 0), ("New Private Window", "n", CMD | SHIFT, 1)] {
                let it = item(mtm, label, Some(sel!(newWindow:)), key, mods);
                unsafe { it.setTarget(Some(handler)) };
                it.setTag(tag);
                target.addItem(&it);
            }
        }
        if *menu == "File" && *title == "Reopen Closed Tab or Window" {
            target.addItem(&item(mtm, "Close Window", Some(sel!(performClose:)), "w", CMD | SHIFT));
        }
        if title.is_empty() {
            target.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        }
        if *menu == "View" && *title == "Find in Page…" {
            let block = item(mtm, "Block Ads and Trackers", Some(sel!(toggleBlocker:)), "", 0);
            unsafe { block.setTarget(Some(handler)) };
            target.addItem(&block);
        }
        let it = item(mtm, title, Some(sel!(menu:)), key, *mods);
        unsafe { it.setTarget(Some(handler)) };
        it.setTag(i as isize);
        target.addItem(&it);
    }

    let spaces = submenu(mtm, &bar, "Spaces");
    for (title, key, mods, tag) in [("Next Space", "]", CMD | CTRL, pick::NEXT_SPACE), ("Previous Space", "[", CMD | CTRL, pick::PREV_SPACE), ("New Space", "", 0, pick::NEW_SPACE), ("New Folder", "", 0, pick::NEW_FOLDER)] {
        let it = item(mtm, title, Some(sel!(spaceMenu:)), key, mods);
        unsafe { it.setTarget(Some(handler)) };
        it.setTag(tag);
        spaces.addItem(&it);
    }

    let extensions = submenu(mtm, &bar, "Extensions");

    let window = submenu(mtm, &bar, "Window");
    window.addItem(&item(mtm, "Minimize", Some(sel!(performMiniaturize:)), "m", CMD));
    window.addItem(&item(mtm, "Zoom", Some(sel!(performZoom:)), "", 0));
    window.addItem(&item(mtm, "Enter Full Screen", Some(sel!(toggleFullScreen:)), "f", CMD | CTRL));
    app.setWindowsMenu(Some(&window));
    app.setMainMenu(Some(&bar));
    extensions
}
