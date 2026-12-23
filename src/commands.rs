//! Every user-facing action in Dim. (Their shortcuts are in `menu.rs`.)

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
    /// ⇧⌘D: open something beside the page.
    Split,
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
    ToggleMute,
    SplitView,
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
    OpenBlockedPopup,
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
        (Command::ReopenClosedTab, "Reopen Closed Tab or Window", "⇧⌘T"),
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
        (Command::ToggleMute, "Mute or Unmute Tab", ""),
        (Command::SplitView, "Split View", "⇧⌘D"),
        (Command::ToggleVerticalTabs, "Tabs: Switch Between Sidebar and Top Bar", ""),
        (Command::ToggleSidebar, "Toggle Sidebar", "⇧⌘S"),
        (Command::NextTab, "Next Tab", "⌃⇥"),
        (Command::PrevTab, "Previous Tab", "⌃⇧⇥"),
        (Command::Reload, "Reload", "⌘R"),
        (Command::HardReload, "Hard Reload (bypass cache)", "⇧⌘R"),
        (Command::Stop, "Stop Loading", "⌘."),
        (Command::Back, "Go Back", "⌘["),
        (Command::Forward, "Go Forward", "⌘]"),
        (Command::OpenBlockedPopup, "Open Blocked Pop-up", ""),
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
            "toggle-mute" => ToggleMute,
            "split-view" => SplitView,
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
            "open-blocked-popup" => OpenBlockedPopup,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(Command::from_name("select-tab-2"), Some(Command::SelectTab(1)));
        assert_eq!(Command::from_name("select-tab-0"), None);
        assert_eq!(Command::from_name("Reload"), Some(Command::Reload));
        assert_eq!(Command::from_name("no-such-command"), None);
    }

    #[test]
    fn listed_once() {
        for (i, (command, title, _)) in Command::LISTED.iter().enumerate() {
            assert!(!Command::LISTED[..i].iter().any(|(c, t, _)| c == command || t == title), "{title} is listed twice");
        }
    }
}
