//! CEF Views delegates and small widget helpers. Delegates only translate
//! events into `Action`s; all state lives in `Dim`.

use super::{ALLOW_CLOSE, Action, EMBEDDED, StatusButton, cs, dispatch};
use crate::{
    commands::{self, Command, shortcut},
    theme::*,
};
use cef::*;
use std::cell::{Cell, RefCell};

thread_local! {
    /// Current tab width; tab panels read it as their preferred size.
    pub(super) static TAB_W: Cell<i32> = const { Cell::new(TAB_MAX_W) };
    /// Sidebar width (vertical tabs).
    pub(super) static SIDEBAR_W: Cell<i32> = const { Cell::new(220) };
    /// Width of the whole tab strip (tabs end where "+" begins).
    pub(super) static STRIP_W: Cell<i32> = const { Cell::new(TAB_MAX_W) };
    /// Docked DevTools width (drag its left edge to change).
    pub(super) static DEVTOOLS_W: Cell<i32> = const { Cell::new(DEVTOOLS_DEFAULT_W) };
}

pub(super) fn apply_theme(window: &Window) {
    use cef::sys::cef_color_id_t as C;
    let set = |id: C, color: u32| window.set_theme_color(id as i32, color);
    set(C::CEF_ColorTextfieldForeground, TEXT);
    set(C::CEF_ColorTextfieldBackground, ELEVATED);
    set(C::CEF_ColorTextfieldForegroundPlaceholder, TEXT_FAINT);
    set(C::CEF_ColorTextfieldSelectionBackground, SELECTED);
    set(C::CEF_ColorTextfieldSelectionForeground, TEXT);
    set(C::CEF_ColorTextfieldOutline, ELEVATED);
    set(C::CEF_ColorFocusableBorderFocused, TRANSPARENT);
    set(C::CEF_ColorFocusableBorderUnfocused, TRANSPARENT);
    set(C::CEF_ColorLabelForeground, TEXT);
    set(C::CEF_ColorPrimaryBackground, BG);
    set(C::CEF_ColorPrimaryForeground, TEXT);
    set(C::CEF_ColorMenuBackground, ELEVATED);
    set(C::CEF_ColorMenuItemForeground, TEXT);
    set(C::CEF_ColorMenuItemBackgroundSelected, SELECTED);
    set(C::CEF_ColorMenuSeparator, BORDER);
}

fn shortcut_from(event: Option<&KeyEvent>) -> Option<Command> {
    let e = event?;
    if e.type_ != KeyEventType::RAWKEYDOWN {
        return None;
    }
    shortcut(e.windows_key_code, e.modifiers)
}

wrap_window_delegate! {
    pub(super) struct MainWindowDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1280, height: 820 }
        }
        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 520, height: 360 }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            if let Some(w) = window {
                dispatch(Action::WindowCreated(w.clone()));
            }
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            dispatch(Action::MainWindowDestroyed);
        }

        fn on_window_bounds_changed(&self, _window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            super::request_relayout();
        }

        fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            if ALLOW_CLOSE.get() {
                1
            } else {
                super::dispatch_later(Action::Quit);
                0
            }
        }

        // The cef crate defaults these to 0 (CEF's own default is 1).
        fn can_resize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_maximize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_minimize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }

        fn is_frameless(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn with_standard_window_buttons(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn titlebar_height(&self, _window: Option<&mut Window>, titlebar_height: Option<&mut f32>) -> ::std::os::raw::c_int {
            if let Some(h) = titlebar_height {
                *h = TITLEBAR_H as f32;
            }
            1
        }

        fn on_key_event(&self, _window: Option<&mut Window>, event: Option<&KeyEvent>) -> ::std::os::raw::c_int {
            match shortcut_from(event) {
                Some(cmd) => {
                    super::shortcut_command(cmd);
                    1
                }
                None => 0,
            }
        }

        fn on_theme_colors_changed(&self, window: Option<&mut Window>, _chrome_theme: ::std::os::raw::c_int) {
            if let Some(w) = window {
                apply_theme(w);
            }
            dispatch(Action::Repaint);
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// Hosts a script-opened popup (OAuth, payments) in its own window.
wrap_window_delegate! {
    pub(super) struct PopupWindowDelegate {
        browser_view: RefCell<Option<BrowserView>>,
        devtools: bool,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            if self.devtools { Size { width: 1000, height: 760 } } else { Size { width: 560, height: 700 } }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let bv = self.browser_view.borrow();
            let (Some(window), Some(bv)) = (window, bv.as_ref()) else { return };
            apply_theme(window);
            window.set_to_fill_layout();
            window.add_child_view(Some(&mut View::from(bv)));
            window.show();
            bv.request_focus();
            dispatch(Action::PopupWindowCreated(window.clone()));
        }

        fn on_window_destroyed(&self, window: Option<&mut Window>) {
            *self.browser_view.borrow_mut() = None;
            if let Some(w) = window {
                dispatch(Action::PopupWindowDestroyed(w.clone()));
            }
        }

        fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            let bv = self.browser_view.borrow();
            match bv.as_ref().and_then(|v| v.browser()).and_then(|b| b.host()) {
                Some(host) => host.try_close_browser(),
                None => 1,
            }
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_maximize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_minimize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }

        fn window_runtime_style(&self) -> RuntimeStyle {
            if self.devtools { RuntimeStyle::CHROME } else { RuntimeStyle::ALLOY }
        }
    }
}

// `tab`: the tab this view shows. `devtools_of`: set for the DevTools of
// that tab. Both None: a script popup.
wrap_browser_view_delegate! {
    pub(super) struct DimBrowserViewDelegate {
        tab: Option<u32>,
        devtools_of: Option<u32>,
    }

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _browser_view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(b) = browser else { return };
            if let Some(tab) = self.tab {
                EMBEDDED.with(|t| t.borrow_mut().insert(b.identifier()));
                dispatch(Action::BrowserCreated { tab, browser: b.clone() });
            } else if let Some(tab) = self.devtools_of {
                EMBEDDED.with(|t| t.borrow_mut().insert(b.identifier()));
                dispatch(Action::DevToolsBrowserCreated { tab, browser: b.clone() });
            }
        }

        fn delegate_for_popup_browser_view(
            &self,
            _browser_view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            is_devtools: ::std::os::raw::c_int,
        ) -> Option<BrowserViewDelegate> {
            let devtools_of = if is_devtools != 0 { self.tab } else { None };
            Some(DimBrowserViewDelegate::new(None, devtools_of))
        }

        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            is_devtools: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let Some(popup) = popup_browser_view else { return 0 };
            // CEF only supports Chrome-style DevTools, and an Alloy window
            // can't host a Chrome-style view, so DevTools get their own window.
            let devtools = is_devtools != 0;
            let mut delegate = PopupWindowDelegate::new(RefCell::new(Some(popup.clone())), devtools);
            window_create_top_level(Some(&mut delegate));
            1
        }

        fn on_gesture_command(&self, _browser_view: Option<&mut BrowserView>, gesture_command: GestureCommand) -> ::std::os::raw::c_int {
            if self.tab.is_none() {
                return 0;
            }
            let cmd = if gesture_command == GestureCommand::BACK { Command::Back } else { Command::Forward };
            dispatch(Action::Command(cmd));
            1
        }

        fn chrome_toolbar_type(&self, _browser_view: Option<&mut BrowserView>) -> ChromeToolbarType {
            ChromeToolbarType::NONE
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

// A panel with a fixed preferred size (CEF ignores sizes with a 0 side).
wrap_panel_delegate! {
    pub(super) struct SizedPanel {
        width: i32,
        height: i32,
        notify_layout: bool,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: self.width, height: self.height }
        }
        fn on_layout_changed(&self, _view: Option<&mut View>, _new_bounds: Option<&Rect>) {
            if self.notify_layout {
                super::request_relayout();
            }
        }
    }

    impl PanelDelegate {}
}

wrap_panel_delegate! {
    pub(super) struct DevToolsPaneDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: DEVTOOLS_W.get(), height: 100 }
        }
    }

    impl PanelDelegate {}
}

wrap_panel_delegate! {
    pub(super) struct SidebarDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: SIDEBAR_W.get(), height: 100 }
        }
    }

    impl PanelDelegate {}
}

wrap_panel_delegate! {
    pub(super) struct StripDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: STRIP_W.get().max(1), height: TAB_H }
        }
    }

    impl PanelDelegate {}
}

wrap_panel_delegate! {
    pub(super) struct TabPanelDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: TAB_W.get(), height: TAB_H }
        }
    }

    impl PanelDelegate {}
}

fn hovered(button: &Option<&mut Button>) -> bool {
    button.as_ref().is_some_and(|b| {
        let s = b.state();
        s == ButtonState::HOVERED || s == ButtonState::PRESSED
    })
}

wrap_button_delegate! {
    pub(super) struct TabTitleDelegate {
        tab: u32,
    }

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            dispatch(Action::ActivateTab(self.tab));
        }
        fn on_button_state_changed(&self, button: Option<&mut Button>) {
            dispatch(Action::TabHover { tab: self.tab, close_button: false, on: hovered(&button) });
        }
    }
}

wrap_button_delegate! {
    pub(super) struct TabCloseDelegate {
        tab: u32,
    }

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            // The tab (and this button) goes away: not while we're inside its click.
            super::dispatch_later(Action::CloseTab(self.tab));
        }
        fn on_button_state_changed(&self, button: Option<&mut Button>) {
            dispatch(Action::TabHover { tab: self.tab, close_button: true, on: hovered(&button) });
        }
    }
}

wrap_button_delegate! {
    pub(super) struct PlusDelegate {}

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            dispatch(Action::Command(Command::Palette(crate::commands::PaletteMode::NewTab)));
        }
        fn on_button_state_changed(&self, button: Option<&mut Button>) {
            dispatch(Action::PlusHover(hovered(&button)));
        }
    }
}

wrap_button_delegate! {
    pub(super) struct CommandButtonDelegate {
        cmd: Command,
    }

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            dispatch(Action::Command(self.cmd));
        }
    }
}

wrap_button_delegate! {
    pub(super) struct StatusButtonDelegate {
        which: StatusButton,
    }

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            dispatch(Action::StatusButton(self.which));
        }
    }
}

wrap_button_delegate! {
    pub(super) struct RowDelegate {
        index: usize,
    }

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            dispatch(Action::PaletteActivate(self.index));
        }
    }
}

wrap_button_delegate! {
    pub(super) struct PromptButtonDelegate {
        allow: bool,
    }

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {
            dispatch(Action::PromptAnswer { allow: self.allow });
        }
    }
}

wrap_button_delegate! {
    pub(super) struct InertDelegate {}

    impl ViewDelegate {}

    impl ButtonDelegate {
        fn on_button_pressed(&self, _button: Option<&mut Button>) {}
    }
}

wrap_textfield_delegate! {
    pub(super) struct PaletteInputDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: PALETTE_W - 2 - 2 * PALETTE_PAD, height: PALETTE_INPUT_H }
        }
    }

    impl TextfieldDelegate {
        fn on_key_event(&self, _textfield: Option<&mut Textfield>, event: Option<&KeyEvent>) -> ::std::os::raw::c_int {
            let Some(e) = event else { return 0 };
            if e.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            let code = e.windows_key_code;
            let ctrl_nav = e.modifiers & commands::CTRL != 0
                && (code == b'N' as i32 || code == b'P' as i32);
            if matches!(code, commands::VK_RETURN | commands::VK_ESCAPE | commands::VK_UP | commands::VK_DOWN | commands::VK_TAB)
                || ctrl_nav
            {
                dispatch(Action::PaletteKey { code, modifiers: e.modifiers });
                return 1;
            }
            match shortcut(code, e.modifiers) {
                Some(cmd) => {
                    super::shortcut_command(cmd);
                    1
                }
                None => 0,
            }
        }

        fn on_after_user_action(&self, _textfield: Option<&mut Textfield>) {
            dispatch(Action::PaletteInput);
        }
    }
}

pub(super) fn label_button(delegate: &mut ButtonDelegate, text: &str, font: &str) -> LabelButton {
    let b = label_button_create(Some(delegate), Some(&cs(text))).expect("label button");
    b.set_font_list(Some(&cs(font)));
    b.set_ink_drop_enabled(0);
    b.set_focusable(0);
    b.set_background_color(TRANSPARENT);
    b.set_enabled_text_colors(TEXT_MUTED);
    b
}

/// A small clickable text button (status line, titlebar).
pub(super) fn glyph_button(delegate: &mut ButtonDelegate, text: &str, width: i32, height: i32) -> LabelButton {
    let b = label_button(delegate, text, FONT_SMALL);
    b.set_horizontal_alignment(HorizontalAlignment::CENTER);
    b.set_minimum_size(Some(&Size { width, height }));
    b.set_maximum_size(Some(&Size { width, height }));
    b.set_text_color(ButtonState::HOVERED, TEXT);
    b.set_text_color(ButtonState::PRESSED, ACCENT);
    b
}

pub(super) fn box_layout(panel: &Panel, horizontal: bool, cross: AxisAlignment, spacing: i32, insets: Insets) -> Option<BoxLayout> {
    panel.set_to_box_layout(Some(&BoxLayoutSettings {
        horizontal: horizontal as i32,
        between_child_spacing: spacing,
        cross_axis_alignment: cross,
        main_axis_alignment: AxisAlignment::START,
        inside_border_insets: insets,
        ..Default::default()
    }))
}

pub(super) fn insets(top: i32, left: i32, bottom: i32, right: i32) -> Insets {
    Insets { top, left, bottom, right }
}

pub(super) fn add(parent: &Panel, child: &impl ViewLike) {
    parent.add_child_view(Some(&mut child.view()));
}

/// Anything convertible to a `View` (for terse layout code).
pub(super) trait ViewLike {
    fn view(&self) -> View;
}

macro_rules! view_like {
    ($($t:ty),*) => {$(
        impl ViewLike for $t {
            fn view(&self) -> View {
                View::from(self)
            }
        }
    )*};
}
view_like!(Panel, LabelButton, Textfield, BrowserView);

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The start page: recent sites (keys 1–9 open them) and the essentials.
/// `recent` is (title, url), most relevant first.
pub(super) fn start_page_url(recent: &[(String, String)], bookmarks: &[(String, String)]) -> String {
    let mut items = String::new();
    for (i, (title, url)) in recent.iter().take(9).enumerate() {
        let host = crate::omnibox::display_url(url);
        let title = if title.is_empty() { host.clone() } else { title.clone() };
        items.push_str(&format!(
            r#"<a href="{u}" data-k="{k}"><kbd>{k}</kbd><span class=t>{t}</span><span class=h>{h}</span></a>"#,
            u = html_escape(url),
            k = i + 1,
            t = html_escape(&crate::palette::truncate(&title, 60)),
            h = html_escape(&crate::palette::truncate(&host, 40)),
        ));
    }
    let mut recent_block = if items.is_empty() {
        String::new()
    } else {
        format!(r#"<section><h2>recent</h2><nav>{items}</nav></section>"#)
    };
    if !bookmarks.is_empty() {
        let mut marks = String::new();
        for (title, url) in bookmarks {
            let host = crate::omnibox::display_url(url);
            let title = if title.is_empty() { host.clone() } else { title.clone() };
            marks.push_str(&format!(
                r#"<a href="{u}"><kbd>★</kbd><span class=t>{t}</span><span class=h>{h}</span></a>"#,
                u = html_escape(url),
                t = html_escape(&crate::palette::truncate(&title, 60)),
                h = html_escape(&crate::palette::truncate(&host, 40)),
            ));
        }
        recent_block = format!(r#"<section><h2>bookmarks</h2><nav>{marks}</nav></section>{recent_block}"#);
    }
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Dim</title>
<style>
:root{{color-scheme:dark}}
html,body{{margin:0;height:100%;background:#0D0F12;color:#D7DCE3;font:13px/1.6 Menlo,ui-monospace,monospace}}
main{{min-height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:34px;padding:40px 0;box-sizing:border-box}}
h1{{margin:0;font:600 40px -apple-system,BlinkMacSystemFont,sans-serif;letter-spacing:-.03em}}
h1 span{{color:#74A7FF}}
section{{width:min(560px,86vw)}}
h2{{margin:0 0 8px;font-size:11px;font-weight:400;color:#555D6B;text-transform:uppercase;letter-spacing:.12em}}
nav a{{display:flex;gap:14px;align-items:baseline;padding:6px 10px;margin:0 -10px;color:#D7DCE3;text-decoration:none;border-radius:6px}}
nav a:hover,nav a:focus{{background:#1A1D23;outline:none}}
kbd{{font:inherit;color:#74A7FF;width:1ch}}
.t{{flex:1;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}
.h{{color:#555D6B}}
table{{border-collapse:collapse;color:#8A93A3}}
td{{padding:3px 0}} td:first-child{{color:#D7DCE3;padding-right:18px;white-space:nowrap;font:13px -apple-system,BlinkMacSystemFont,sans-serif}}
</style></head><body><main><h1>dim<span>.</span></h1>{recent_block}
<section><h2>keys</h2><table>
<tr><td>⌘K</td><td>command palette — tabs, history, commands</td></tr>
<tr><td>⌘L / ⌘T</td><td>go to address / new tab · :3000 → localhost</td></tr>
<tr><td>⌘F</td><td>find in page</td></tr>
<tr><td>⌘1–9  ⌃⇥</td><td>switch tabs</td></tr>
<tr><td>⌥⌘I</td><td>devtools</td></tr>
</table></section></main>
<script>
addEventListener('keydown', e => {{
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  const a = document.querySelector('a[data-k="' + e.key + '"]');
  if (a) {{ e.preventDefault(); location.href = a.href; }}
}});
</script></body></html>"#
    );
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~:;,/=()!*'".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(super) fn is_start_page(url: &str) -> bool {
    url.starts_with("data:text/html")
}
