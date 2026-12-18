//! Dim's look: a dark, low-chrome, terminal-flavored palette (ARGB).

pub const BG: u32 = 0xFF0D0F12;
pub const SURFACE: u32 = 0xFF121418;
pub const ELEVATED: u32 = 0xFF1A1D23;
pub const BORDER: u32 = 0xFF22262E;
/// Frame around floating panels, visible against dark pages.
pub const FRAME: u32 = 0xFF353B47;
pub const SELECTED: u32 = 0xFF27303F;
pub const TAB_ACTIVE: u32 = 0xFF1E222A;
pub const TAB_HOVER: u32 = 0xFF181B21;
pub const TEXT: u32 = 0xFFD7DCE3;
pub const TEXT_MUTED: u32 = 0xFF8A93A3;
pub const TEXT_FAINT: u32 = 0xFF555D6B;
pub const ACCENT: u32 = 0xFF74A7FF;
pub const WARN: u32 = 0xFFE5C07B;
pub const TRANSPARENT: u32 = 0x00000000;

pub const FONT: &str = ".AppleSystemUIFont, 12px";
pub const FONT_SMALL: &str = "Menlo, 11px";
pub const FONT_GLYPH: &str = ".AppleSystemUIFont, 14px";
/// Shortcut hints (⌘1, ⌘K): Menlo has no ⌘, so macOS would substitute a
/// mismatched fallback glyph next to Menlo digits. The system font has both.
pub const FONT_HINT: &str = ".AppleSystemUIFont, 11px";
pub const FONT_PALETTE_INPUT: &str = "Menlo, 14px";
pub const FONT_PALETTE_ROW: &str = ".AppleSystemUIFont, 13px";

/// Top bar: traffic lights + page title (drags the window).
pub const TITLEBAR_H: i32 = 30;
/// Tab bar under it, same height as the status line at the bottom.
pub const TABBAR_H: i32 = 30;
pub const STATUSBAR_H: i32 = 30;
pub const PROGRESS_H: i32 = 2;
/// Room for the macOS traffic lights on the left of the tab strip.
pub const TRAFFIC_LIGHTS_W: i32 = 84;
pub const TAB_MIN_W: i32 = 30;
pub const TAB_MAX_W: i32 = 240;
pub const TAB_H: i32 = TABBAR_H;
/// Accent underline under the active tab.
pub const TAB_INDICATOR_H: i32 = 2;
/// Left slot (favicon) and right slot (⌘N hint / ×) of a tab.
pub const TAB_ICON_W: i32 = 24;
pub const TAB_SLOT_W: i32 = 22;
/// The × sits on a small square chip.
pub const TAB_CLOSE_BOX: i32 = 22;
pub const CHIP: u32 = 0xFF2B313C;
pub const CHIP_HOVER: u32 = 0xFF3B4352;
pub const FONT_CLOSE: &str = ".AppleSystemUIFont, 15px";
pub const TAB_PLUS_W: i32 = 38;
pub const DEVTOOLS_DEFAULT_W: i32 = 560;

pub const PALETTE_W: i32 = 660;
pub const PALETTE_PAD: i32 = 6;
pub const PALETTE_TOP: i32 = TITLEBAR_H + TABBAR_H + 16;
pub const PALETTE_ROWS: usize = 10;
pub const PALETTE_ROW_H: i32 = 28;
pub const PALETTE_FOOTER_H: i32 = 26;
pub const PALETTE_INPUT_H: i32 = 38;

pub const PROMPT_W: i32 = 640;
/// Height of a tab row in the sidebar.
pub const SIDE_ROW_H: i32 = 30;
