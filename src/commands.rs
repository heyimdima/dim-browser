//! Every user-facing action in Dim, and the keyboard map that triggers them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode {
    /// ⌘K: everything — tabs, commands, history, URL/search.
    All,
    /// ⌘L: edit the current tab's address.
    Navigate,
    /// ⌘T: open something in a new tab.
    NewTab,
    /// ⌘F: find in page.
    Find,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Palette(PaletteMode),
    CloseTab,
    ReopenClosedTab,
    DuplicateTab,
    MoveTabLeft,
    MoveTabRight,
    CloseOtherTabs,
    CloseTabsToRight,
    SleepOtherTabs,
    ToggleVerticalTabs,
    ToggleSidebar,
    NextTab,
    PrevTab,
    SelectTab(usize),
    SelectLastTab,
    Reload,
    HardReload,
    Stop,
    Back,
    Forward,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    DevTools,
    ViewSource,
    Print,
    ShowDownloads,
    ClearHistory,
    OpenSettings,
    CheckForUpdates,
    CopyUrl,
    CopyMarkdownLink,
    ClearSiteData,
    ClearAllSiteData,
    ShowHistory,
    ShowWelcome,
    NewWindow,
    NewPrivateWindow,
    NewSpace,
    InkTheme,
    NextSpace,
    PrevSpace,
    NewFolder,
    Quit,
}

impl Command {
    /// Commands listed in the palette: (command, title, shortcut hint).
    pub const LISTED: &'static [(Command, &'static str, &'static str)] = &[
        (Command::Palette(PaletteMode::NewTab), "New Tab", "⌘T"),
        (Command::Palette(PaletteMode::Navigate), "Open Location", "⌘L"),
        (Command::Palette(PaletteMode::Find), "Find in Page", "⌘F"),
        (Command::CloseTab, "Close Tab", "⌘W"),
        (Command::ReopenClosedTab, "Reopen Closed Tab", "⇧⌘T"),
        (Command::DuplicateTab, "Duplicate Tab", ""),
        (Command::ShowDownloads, "Show Downloads Folder", "⌥⌘L"),
        (Command::ClearHistory, "Clear Browsing History", ""),
        (Command::OpenSettings, "Settings…", "⌘,"),
        (Command::NewWindow, "New Window", "⌘N"),
        (Command::NewPrivateWindow, "New Private Window", "⇧⌘N"),
        (Command::NewSpace, "New Space", ""),
        (Command::InkTheme, "Ink Theme for This Space", ""),
        (Command::NextSpace, "Next Space", "⌃⌘]"),
        (Command::PrevSpace, "Previous Space", "⌃⌘["),
        (Command::NewFolder, "New Folder", ""),
        (Command::ShowHistory, "Show History", "⌘Y"),
        (Command::ShowWelcome, "Welcome Tour", ""),
        (Command::CheckForUpdates, "Check for Updates", ""),
        (Command::MoveTabLeft, "Move Tab Left", "⌃⇧PgUp"),
        (Command::MoveTabRight, "Move Tab Right", "⌃⇧PgDn"),
        (Command::CloseOtherTabs, "Close Other Tabs", ""),
        (Command::CloseTabsToRight, "Close Tabs to the Right", ""),
        (Command::SleepOtherTabs, "Sleep Other Tabs (free memory)", ""),
        (Command::ToggleVerticalTabs, "Tabs: Switch Between Sidebar and Top Bar", ""),
        (Command::ToggleSidebar, "Toggle Sidebar", "⇧⌘S"),
        (Command::NextTab, "Next Tab", "⌃⇥"),
        (Command::PrevTab, "Previous Tab", "⌃⇧⇥"),
        (Command::Reload, "Reload", "⌘R"),
        (Command::HardReload, "Hard Reload (bypass cache)", "⇧⌘R"),
        (Command::Stop, "Stop Loading", "⌘."),
        (Command::Back, "Go Back", "⌘["),
        (Command::Forward, "Go Forward", "⌘]"),
        (Command::ZoomIn, "Zoom In", "⌘="),
        (Command::ZoomOut, "Zoom Out", "⌘-"),
        (Command::ZoomReset, "Actual Size", "⌘0"),
        (Command::DevTools, "Toggle Developer Tools", "⌥⌘I"),
        (Command::ViewSource, "View Page Source", "⌥⌘U"),
        (Command::Print, "Print…", "⌘P"),
        (Command::CopyUrl, "Copy URL", "⇧⌘C"),
        (Command::CopyMarkdownLink, "Copy as Markdown Link", "⌥⇧⌘C"),
        (Command::ClearSiteData, "Clear This Site’s Data (cookies, storage, cache)", ""),
        (Command::ClearAllSiteData, "Clear All Website Data…", ""),
        (Command::Quit, "Quit Dim", "⌘Q"),
    ];

    /// Parse a command name (used by `dimctl cmd <name>`), e.g. "reload",
    /// "new-tab", "select-tab-3".
    pub fn from_name(name: &str) -> Option<Command> {
        use Command::*;
        let n = name.to_ascii_lowercase().replace('_', "-");
        if let Some(i) = n.strip_prefix("select-tab-") {
            return i.parse::<usize>().ok().filter(|i| *i >= 1).map(|i| SelectTab(i - 1));
        }
        Some(match n.as_str() {
            "palette" | "command-palette" => Palette(PaletteMode::All),
            "new-tab" => Palette(PaletteMode::NewTab),
            "open-location" | "navigate" => Palette(PaletteMode::Navigate),
            "find" => Palette(PaletteMode::Find),
            "close-tab" => CloseTab,
            "reopen-closed-tab" => ReopenClosedTab,
            "duplicate-tab" => DuplicateTab,
            "move-tab-left" => MoveTabLeft,
            "move-tab-right" => MoveTabRight,
            "close-other-tabs" => CloseOtherTabs,
            "close-tabs-to-right" => CloseTabsToRight,
            "sleep-other-tabs" => SleepOtherTabs,
            "toggle-vertical-tabs" => ToggleVerticalTabs,
            "toggle-sidebar" => ToggleSidebar,
            "next-tab" => NextTab,
            "prev-tab" | "previous-tab" => PrevTab,
            "last-tab" => SelectLastTab,
            "reload" => Reload,
            "hard-reload" => HardReload,
            "stop" => Stop,
            "back" => Back,
            "forward" => Forward,
            "zoom-in" => ZoomIn,
            "zoom-out" => ZoomOut,
            "zoom-reset" => ZoomReset,
            "devtools" => DevTools,
            "view-source" => ViewSource,
            "print" => Print,
            "show-downloads" => ShowDownloads,
            "clear-history" => ClearHistory,
            "open-settings" => OpenSettings,
            "check-for-updates" => CheckForUpdates,
            "copy-url" => CopyUrl,
            "copy-markdown-link" => CopyMarkdownLink,
            "clear-site-data" => ClearSiteData,
            "clear-all-site-data" => ClearAllSiteData,
            "history" | "show-history" => ShowHistory,
            "welcome" => ShowWelcome,
            "new-window" => NewWindow,
            "new-private-window" => NewPrivateWindow,
            "new-space" => NewSpace,
            "ink-theme" => InkTheme,
            "next-space" => NextSpace,
            "prev-space" => PrevSpace,
            "new-folder" => NewFolder,
            "quit" => Quit,
            _ => return None,
        })
    }
}

// Modifier bits from cef_event_flags_t.
pub const SHIFT: u32 = 1 << 1;
pub const CTRL: u32 = 1 << 2;
pub const ALT: u32 = 1 << 3;
pub const CMD: u32 = 1 << 7;
const MODS: u32 = SHIFT | CTRL | ALT | CMD;

// Windows virtual-key codes (CEF reports these on every platform).
pub const VK_BACK: i32 = 0x08;
pub const VK_TAB: i32 = 0x09;
pub const VK_RETURN: i32 = 0x0D;
pub const VK_ESCAPE: i32 = 0x1B;
pub const VK_SPACE: i32 = 0x20;
pub const VK_PRIOR: i32 = 0x21; // Page Up
pub const VK_NEXT: i32 = 0x22; // Page Down
pub const VK_LEFT: i32 = 0x25;
pub const VK_UP: i32 = 0x26;
pub const VK_RIGHT: i32 = 0x27;
pub const VK_DOWN: i32 = 0x28;
pub const VK_OEM_1: i32 = 0xBA; // ;
pub const VK_OEM_PLUS: i32 = 0xBB; // =
pub const VK_OEM_COMMA: i32 = 0xBC;
pub const VK_OEM_MINUS: i32 = 0xBD;
pub const VK_OEM_PERIOD: i32 = 0xBE;
pub const VK_OEM_2: i32 = 0xBF; // /
pub const VK_OEM_4: i32 = 0xDB; // [
pub const VK_OEM_6: i32 = 0xDD; // ]

const fn key(c: u8) -> i32 {
    c as i32
}

/// Map a key-down to a Dim command. `modifiers` are cef event flags.
/// On Linux/Windows "⌘" is Ctrl.
pub fn shortcut(code: i32, modifiers: u32) -> Option<Command> {
    let m = modifiers & MODS;
    let p = if cfg!(target_os = "macos") { CMD } else { CTRL };
    let ps = p | SHIFT;
    let pa = p | ALT;

    use Command::*;
    Some(match (m, code) {
        (x, c) if x == p && c == key(b'T') => Palette(PaletteMode::NewTab),
        (x, c) if x == p && c == key(b'L') => Palette(PaletteMode::Navigate),
        (x, c) if x == p && c == key(b'K') => Palette(PaletteMode::All),
        (x, c) if x == ps && c == key(b'P') => Palette(PaletteMode::All),
        (x, c) if x == p && c == key(b'F') => Palette(PaletteMode::Find),
        (x, c) if x == p && c == key(b'P') => Print,
        (x, c) if x == p && c == key(b'W') => CloseTab,
        (x, c) if x == ps && c == key(b'T') => ReopenClosedTab,
        (x, c) if x == ps && c == key(b'S') => ToggleSidebar,
        (x, c) if x == pa && c == key(b'L') => ShowDownloads,
        (x, VK_OEM_COMMA) if x == p => OpenSettings,
        (x, c) if x == p && c == key(b'R') => Reload,
        (x, c) if x == ps && c == key(b'R') => HardReload,
        (x, VK_OEM_PERIOD) if x == p => Stop,
        (x, c) if x == p && (c == VK_OEM_4 || c == VK_LEFT) => Back,
        (x, c) if x == p && (c == VK_OEM_6 || c == VK_RIGHT) => Forward,
        (x, VK_OEM_6) if x == ps => NextTab,
        (x, VK_OEM_4) if x == ps => PrevTab,
        (x, c) if x == p | ALT && c == VK_RIGHT => NextTab,
        (x, c) if x == p | ALT && c == VK_LEFT => PrevTab,
        (x, VK_PRIOR) if x == CTRL | SHIFT => MoveTabLeft,
        (x, VK_NEXT) if x == CTRL | SHIFT => MoveTabRight,
        (CTRL, VK_PRIOR) => PrevTab,
        (CTRL, VK_NEXT) => NextTab,
        (CTRL, VK_TAB) => NextTab,
        (x, VK_TAB) if x == CTRL | SHIFT => PrevTab,
        (x, c) if x == p && (b'1' as i32..=b'8' as i32).contains(&c) => {
            SelectTab((c - b'1' as i32) as usize)
        }
        (x, c) if x == p && c == key(b'9') => SelectLastTab,
        (x, VK_OEM_PLUS) if x == p || x == ps => ZoomIn,
        (x, VK_OEM_MINUS) if x == p => ZoomOut,
        (x, c) if x == p && c == key(b'0') => ZoomReset,
        (x, c) if x == pa && (c == key(b'I') || c == key(b'J')) => DevTools,
        (x, c) if x == pa && c == key(b'U') => ViewSource,
        (x, c) if x == ps && c == key(b'C') => CopyUrl,
        (x, c) if x == ps | ALT && c == key(b'C') => CopyMarkdownLink,
        (x, c) if x == p && c == key(b'Q') => Quit,
        _ => return None,
    })
}

/// Parse "cmd+shift+t", "ctrl+tab", "enter", "a", "." into (vk, flags).
/// Used by the control socket to synthesize real key presses.
pub fn parse_key(spec: &str) -> Option<(i32, u32)> {
    let mut flags = 0;
    let mut code = None;
    for part in spec.split('+') {
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "meta" | "super" => flags |= CMD,
            "ctrl" | "control" => flags |= CTRL,
            "alt" | "opt" | "option" => flags |= ALT,
            "shift" => flags |= SHIFT,
            k => code = Some(key_code(k)?),
        }
    }
    code.map(|(c, f)| (c, flags | f))
}

/// The key code (and implied shift) that types `k`.
pub fn key_code(k: &str) -> Option<(i32, u32)> {
    Some(match k {
        "enter" | "return" => (VK_RETURN, 0),
        "esc" | "escape" => (VK_ESCAPE, 0),
        "tab" => (VK_TAB, 0),
        "space" => (VK_SPACE, 0),
        "backspace" => (VK_BACK, 0),
        "up" => (VK_UP, 0),
        "down" => (VK_DOWN, 0),
        "left" => (VK_LEFT, 0),
        "right" => (VK_RIGHT, 0),
        _ => {
            let mut chars = k.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            return char_key(c);
        }
    })
}

pub fn char_key(c: char) -> Option<(i32, u32)> {
    Some(match c {
        'a'..='z' => (c.to_ascii_uppercase() as i32, 0),
        'A'..='Z' => (c as i32, SHIFT),
        '0'..='9' => (c as i32, 0),
        ' ' => (VK_SPACE, 0),
        '.' => (VK_OEM_PERIOD, 0),
        ',' => (VK_OEM_COMMA, 0),
        '/' => (VK_OEM_2, 0),
        '?' => (VK_OEM_2, SHIFT),
        '-' => (VK_OEM_MINUS, 0),
        '_' => (VK_OEM_MINUS, SHIFT),
        '=' => (VK_OEM_PLUS, 0),
        '+' => (VK_OEM_PLUS, SHIFT),
        ';' => (VK_OEM_1, 0),
        ':' => (VK_OEM_1, SHIFT),
        '[' => (VK_OEM_4, 0),
        ']' => (VK_OEM_6, 0),
        _ => return None,
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn mapping() {
        assert_eq!(shortcut(b'T' as i32, CMD), Some(Command::Palette(PaletteMode::NewTab)));
        assert_eq!(shortcut(b'T' as i32, CMD | SHIFT), Some(Command::ReopenClosedTab));
        assert_eq!(shortcut(b'3' as i32, CMD), Some(Command::SelectTab(2)));
        assert_eq!(shortcut(VK_TAB, CTRL), Some(Command::NextTab));
        // Plain typing and clipboard shortcuts must pass through to the page.
        assert_eq!(shortcut(b'T' as i32, 0), None);
        assert_eq!(shortcut(b'C' as i32, CMD), None);
        assert_eq!(shortcut(b'V' as i32, CMD), None);
        assert_eq!(shortcut(b'A' as i32, CMD), None);
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_key("cmd+shift+t"), Some((b'T' as i32, CMD | SHIFT)));
        assert_eq!(parse_key("enter"), Some((VK_RETURN, 0)));
        assert_eq!(parse_key(":"), Some((VK_OEM_1, SHIFT)));
        assert_eq!(Command::from_name("select-tab-2"), Some(Command::SelectTab(1)));
        assert_eq!(Command::from_name("Reload"), Some(Command::Reload));
        for (c, _, _) in Command::LISTED {
            let _ = c;
        }
    }
}
