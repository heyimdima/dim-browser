//! Window layout: titlebar (tabs), progress hairline, page area, status
//! line. Plus relayout, drag regions, fullscreen, session.

use super::{
    Dim, StatusButton, cs,
    views::{self, *},
};
use crate::{
    commands::{Command, PaletteMode},
    omnibox, palette,
    store::Session,
    theme::*,
};
use cef::*;
use std::cell::{Cell, RefCell};

pub(super) struct Chrome {
    pub titlebar: Panel,
    pub title_label: LabelButton,
    pub title_rule: Panel,
    pub tabbar: Panel,
    pub tabstrip: Panel,
    pub sidebar: Panel,
    pub side_rule: Panel,
    pub side_new: LabelButton,
    pub side_new_rule: Panel,
    pub sidestrip: Panel,
    pub side_scroll: ScrollView,
    /// Which strip the tab panels currently live in (true = sidebar).
    pub tabs_in_sidebar: Cell<bool>,
    pub new_tab: LabelButton,
    pub plus_cell: Panel,
    pub plus_sep: Panel,
    pub plus_end: Panel,
    plus_bg: Cell<u32>,
    pub progress: Panel,
    pub progress_layout: BoxLayout,
    pub progress_bar: Panel,
    pub progress_rest: Panel,
    pub body: Panel,
    pub content: Panel,
    pub divider: Panel,
    pub devtools_pane: Panel,
    /// Holds the DevTools views (under the pane's header).
    pub devtools_holder: Panel,
    pub dt_header: Panel,
    pub dt_label: LabelButton,
    pub dt_close: LabelButton,
    // What's currently on screen, so refreshes can skip unchanged views.
    shown_status: RefCell<Option<StatusLook>>,
    shown_progress: Cell<i32>,
    pub shown_devtools: Cell<Option<(bool, i32)>>,
    pub status: Panel,
    pub status_rule: Panel,
    pub back: LabelButton,
    pub forward: LabelButton,
    pub reload: LabelButton,
    pub address: LabelButton,
    pub notice: LabelButton,
    pub info: LabelButton,
    pub palette_btn: LabelButton,
}

/// Everything the status line, top bar and window title display.
#[derive(PartialEq)]
struct StatusLook {
    can_back: bool,
    can_forward: bool,
    loading: bool,
    address: String,
    address_color: u32,
    notice: String,
    info: String,
    title: String,
}

impl Chrome {
    /// Colors of fixed controls. Set after the views are attached (colors
    /// set earlier can be dropped) and again on theme changes.
    pub fn paint_static(&self) {
        self.new_tab.set_background_color(self.plus_bg.get());
        self.new_tab.set_enabled_text_colors(TEXT_MUTED);
        self.new_tab.set_text_color(ButtonState::HOVERED, TEXT);
        // The bars themselves, their hairlines and the page backdrop.
        for p in [&self.titlebar, &self.tabbar, &self.status, &self.sidebar, &self.sidestrip] {
            p.set_background_color(SURFACE);
        }
        self.side_scroll.set_background_color(SURFACE);
        for p in [&self.side_rule, &self.side_new_rule] {
            p.set_background_color(BORDER);
        }
        self.side_new.set_background_color(self.plus_bg.get());
        self.side_new.set_enabled_text_colors(TEXT_MUTED);
        self.side_new.set_text_color(ButtonState::HOVERED, TEXT);
        for p in [&self.title_rule, &self.status_rule, &self.plus_sep, &self.plus_end, &self.progress, &self.divider] {
            p.set_background_color(BORDER);
        }
        self.progress_bar.set_background_color(ACCENT);
        self.content.set_background_color(BG);
        // Labels and buttons sitting on a bar take the bar's color.
        for b in [
            &self.title_label,
            &self.back,
            &self.forward,
            &self.reload,
            &self.address,
            &self.notice,
            &self.info,
            &self.palette_btn,
        ] {
            b.set_background_color(SURFACE);
        }
    }

    /// The "+" cell lights up like a hovered tab.
    pub fn set_plus_hover(&self, hovered: bool) {
        let bg = if hovered { TAB_HOVER } else { SURFACE };
        if self.plus_bg.replace(bg) != bg {
            self.new_tab.set_background_color(bg);
            self.plus_cell.set_background_color(bg);
            self.side_new.set_background_color(bg);
        }
    }

    /// Forget what's on screen (next refresh repaints everything).
    pub fn invalidate(&self) {
        self.shown_status.replace(None);
        self.shown_progress.set(-1);
        self.shown_devtools.set(None);
    }
}

/// Plain http to anything but this machine.
fn is_insecure(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    !(host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "[::1]" || host == "0.0.0.0")
}

/// URL as shown in the status line: drop https:// (the default), keep
/// http:// visible so insecure pages stand out.
fn status_url(url: &str) -> String {
    if views::is_start_page(url) {
        return String::new();
    }
    url.strip_prefix("https://").unwrap_or(url).to_string()
}

impl Dim {
    pub(super) fn build_window(&mut self, window: Window) {
        apply_theme(&window);
        window.set_background_color(BG);
        window.set_title(Some(&cs("Dim")));
        let root_panel = Panel::from(&window);
        let root = box_layout(&root_panel, false, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("root layout");

        // Top bar (like Ghostty): traffic lights + the page title, centered.
        // All of it drags the window.
        let titlebar = panel_create(Some(&mut SizedPanel::new(1, TITLEBAR_H, true))).expect("titlebar");
        titlebar.set_background_color(SURFACE);
        let tl = box_layout(&titlebar, true, AxisAlignment::CENTER, 0, insets(0, TRAFFIC_LIGHTS_W, 0, TRAFFIC_LIGHTS_W))
            .expect("titlebar layout");
        let title_label = label_button(&mut InertDelegate::new(), "Dim", FONT);
        title_label.set_horizontal_alignment(HorizontalAlignment::CENTER);
        title_label.set_background_color(SURFACE);
        title_label.set_enabled_text_colors(TEXT_MUTED);
        add(&titlebar, &title_label);
        tl.set_flex_for_view(Some(&mut title_label.view()), 1);
        add(&root_panel, &titlebar);
        let title_rule = panel_create(Some(&mut SizedPanel::new(1, 1, false))).expect("rule");
        title_rule.set_background_color(BORDER);
        add(&root_panel, &title_rule);

        // Tab bar: its own row, tabs share the width equally, then "+".
        let tabbar = panel_create(Some(&mut SizedPanel::new(1, TABBAR_H, true))).expect("tabbar");
        tabbar.set_background_color(SURFACE);
        let tbl = box_layout(&tabbar, true, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("tabbar layout");
        let tabstrip = panel_create(Some(&mut StripDelegate::new())).expect("tabstrip");
        box_layout(&tabstrip, true, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0));
        let plus_sep = panel_create(Some(&mut SizedPanel::new(1, TABBAR_H, false))).expect("sep");
        plus_sep.set_background_color(BORDER);
        // "+" is a tab-shaped cell of its own that lights up on hover.
        let new_tab = glyph_button(&mut PlusDelegate::new(), "+", TAB_PLUS_W, TABBAR_H);
        new_tab.set_insets(Some(&insets(0, 0, 0, 0)));
        new_tab.set_font_list(Some(&cs(FONT_CLOSE)));
        new_tab.set_tooltip_text(Some(&cs("New tab (⌘T)")));
        let plus_cell = panel_create(Some(&mut SizedPanel::new(TAB_PLUS_W, TABBAR_H, false))).expect("plus cell");
        plus_cell.set_to_fill_layout();
        add(&plus_cell, &new_tab);
        let plus_end = panel_create(Some(&mut SizedPanel::new(1, TABBAR_H, false))).expect("sep");
        let filler = panel_create(None).expect("filler");
        add(&tabbar, &tabstrip);
        add(&tabbar, &plus_sep);
        add(&tabbar, &plus_cell);
        add(&tabbar, &plus_end);
        add(&tabbar, &filler);
        tbl.set_flex_for_view(Some(&mut filler.view()), 1);
        add(&root_panel, &tabbar);

        // Progress hairline (doubles as the titlebar's bottom border).
        let progress = panel_create(Some(&mut SizedPanel::new(1, PROGRESS_H, false))).expect("progress");
        progress.set_background_color(BORDER);
        let progress_layout = box_layout(&progress, true, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("progress layout");
        let progress_bar = panel_create(None).expect("bar");
        progress_bar.set_background_color(ACCENT);
        let progress_rest = panel_create(None).expect("rest");
        add(&progress, &progress_bar);
        add(&progress, &progress_rest);
        progress_layout.set_flex_for_view(Some(&mut progress_rest.view()), 1);
        add(&root_panel, &progress);

        // Body: page area (all tab views stacked, only the active one
        // visible) | divider | docked DevTools.
        let body = panel_create(None).expect("body");
        let bl = box_layout(&body, true, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("body layout");
        // Sidebar (vertical tabs, like Arc): "+ New Tab" over the tab list.
        SIDEBAR_W.set(self.config.sidebar_width);
        let sidebar = panel_create(Some(&mut SidebarDelegate::new())).expect("sidebar");
        let sbl = box_layout(&sidebar, false, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("sidebar layout");
        let side_new = label_button(&mut PlusDelegate::new(), "+   New Tab", FONT);
        side_new.set_horizontal_alignment(HorizontalAlignment::LEFT);
        side_new.set_minimum_size(Some(&Size { width: 10, height: SIDE_ROW_H }));
        side_new.set_insets(Some(&insets(0, 14, 0, 0)));
        side_new.set_tooltip_text(Some(&cs("New tab (⌘T)")));
        let side_new_rule = panel_create(Some(&mut SizedPanel::new(1, 1, false))).expect("rule");
        let sidestrip = panel_create(None).expect("sidestrip");
        box_layout(&sidestrip, false, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0));
        // The tab list scrolls when there are more tabs than fit.
        let side_scroll = scroll_view_create(None).expect("side scroll");
        side_scroll.set_content_view(Some(&mut sidestrip.view()));
        add(&sidebar, &side_new);
        add(&sidebar, &side_new_rule);
        sidebar.add_child_view(Some(&mut View::from(&side_scroll)));
        sbl.set_flex_for_view(Some(&mut View::from(&side_scroll)), 1);
        sidebar.set_visible(0);
        let side_rule = panel_create(Some(&mut SizedPanel::new(1, 1, false))).expect("side rule");
        side_rule.set_visible(0);
        add(&body, &sidebar);
        add(&body, &side_rule);
        let content = panel_create(None).expect("content");
        content.set_to_fill_layout();
        content.set_background_color(BG);
        let divider = panel_create(Some(&mut SizedPanel::new(1, 1, false))).expect("divider");
        divider.set_background_color(BORDER);
        divider.set_visible(0);
        // DevTools pane: a slim header (label + ×) over the DevTools view.
        let devtools_pane = panel_create(Some(&mut DevToolsPaneDelegate::new())).expect("devtools pane");
        let dpl = box_layout(&devtools_pane, false, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("pane layout");
        devtools_pane.set_background_color(BG);
        devtools_pane.set_visible(0);
        let dt_header = panel_create(Some(&mut SizedPanel::new(1, TABBAR_H, false))).expect("devtools header");
        dt_header.set_background_color(SURFACE);
        let dhl = box_layout(&dt_header, true, AxisAlignment::CENTER, 0, insets(0, 10, 0, 5)).expect("header layout");
        let dt_label = label_button(&mut InertDelegate::new(), "DevTools   ⌥⌘I", FONT_HINT);
        dt_label.set_horizontal_alignment(HorizontalAlignment::LEFT);
        dt_label.set_background_color(SURFACE);
        dt_label.set_enabled_text_colors(TEXT_FAINT);
        // Same × chip as on tabs.
        let dt_close = glyph_button(&mut CommandButtonDelegate::new(Command::DevTools), "×", TAB_CLOSE_BOX, TAB_CLOSE_BOX);
        dt_close.set_insets(Some(&insets(0, 0, 0, 0)));
        dt_close.set_background_color(CHIP);
        dt_close.set_enabled_text_colors(TEXT_MUTED);
        dt_close.set_font_list(Some(&cs(FONT_CLOSE)));
        dt_close.set_tooltip_text(Some(&cs("Close DevTools (⌥⌘I)")));
        add(&dt_header, &dt_label);
        add(&dt_header, &dt_close);
        dhl.set_flex_for_view(Some(&mut dt_label.view()), 1);
        let dt_rule = panel_create(Some(&mut SizedPanel::new(1, 1, false))).expect("rule");
        dt_rule.set_background_color(BORDER);
        let devtools_holder = panel_create(None).expect("devtools holder");
        devtools_holder.set_to_fill_layout();
        devtools_holder.set_background_color(BG);
        add(&devtools_pane, &dt_header);
        add(&devtools_pane, &dt_rule);
        add(&devtools_pane, &devtools_holder);
        dpl.set_flex_for_view(Some(&mut devtools_holder.view()), 1);
        add(&body, &content);
        add(&body, &divider);
        add(&body, &devtools_pane);
        bl.set_flex_for_view(Some(&mut content.view()), 1);
        add(&root_panel, &body);
        root.set_flex_for_view(Some(&mut body.view()), 1);

        // Status line: ‹ › ⟳  url ............ notice   info  ⌘K
        // Hairline above the status line, mirroring the one under the top bar.
        let status_rule = panel_create(Some(&mut SizedPanel::new(1, 1, false))).expect("rule");
        status_rule.set_background_color(BORDER);
        add(&root_panel, &status_rule);
        let status = panel_create(Some(&mut SizedPanel::new(1, STATUSBAR_H, false))).expect("status");
        status.set_background_color(SURFACE);
        let sl = box_layout(&status, true, AxisAlignment::CENTER, 2, insets(0, 6, 0, 6)).expect("status layout");
        let back = glyph_button(&mut StatusButtonDelegate::new(StatusButton::Back), "←", 26, 22);
        back.set_font_list(Some(&cs(FONT_GLYPH)));
        back.set_tooltip_text(Some(&cs("Back (⌘[)")));
        let forward = glyph_button(&mut StatusButtonDelegate::new(StatusButton::Forward), "→", 26, 22);
        forward.set_font_list(Some(&cs(FONT_GLYPH)));
        forward.set_tooltip_text(Some(&cs("Forward (⌘])")));
        let reload = glyph_button(&mut StatusButtonDelegate::new(StatusButton::ReloadOrStop), "↻", 26, 22);
        reload.set_font_list(Some(&cs(FONT_GLYPH)));
        reload.set_tooltip_text(Some(&cs("Reload (⌘R)")));
        let address = label_button(&mut StatusButtonDelegate::new(StatusButton::Address), "", FONT_SMALL);
        address.set_horizontal_alignment(HorizontalAlignment::LEFT);
        address.set_text_color(ButtonState::HOVERED, TEXT);
        address.set_tooltip_text(Some(&cs("Edit address (⌘L)")));
        let notice = label_button(&mut InertDelegate::new(), "", FONT_SMALL);
        notice.set_enabled_text_colors(TEXT);
        let info = label_button(&mut InertDelegate::new(), "", FONT_SMALL);
        info.set_enabled_text_colors(TEXT_FAINT);
        let palette_btn = glyph_button(&mut StatusButtonDelegate::new(StatusButton::Palette), "⌘K", 34, 22);
        palette_btn.set_font_list(Some(&cs(FONT_HINT)));
        palette_btn.set_tooltip_text(Some(&cs("Command palette")));
        for b in [&back, &forward, &reload, &address, &notice, &info, &palette_btn] {
            // Buttons paint an opaque theme background unless told otherwise.
            b.set_background_color(SURFACE);
            add(&status, b);
        }
        sl.set_flex_for_view(Some(&mut address.view()), 1);
        add(&root_panel, &status);

        self.palette = Some(Self::build_palette(&window));
        // Overlays are separate widgets: push the theme to them too.
        window.theme_changed();
        self.window = Some(window.clone());
        self.chrome = Some(Chrome {
            titlebar,
            title_label,
            title_rule,
            tabbar,
            tabstrip,
            sidebar,
            side_rule,
            side_new,
            side_new_rule,
            sidestrip,
            side_scroll,
            tabs_in_sidebar: Cell::new(false),
            new_tab,
            plus_cell,
            plus_sep,
            plus_end,
            plus_bg: Cell::new(SURFACE),
            progress,
            progress_layout,
            progress_bar,
            progress_rest,
            body,
            content,
            divider,
            devtools_pane,
            devtools_holder,
            dt_header,
            dt_label,
            dt_close,
            shown_status: RefCell::new(None),
            shown_progress: Cell::new(-1),
            shown_devtools: Cell::new(None),
            status,
            status_rule,
            back,
            forward,
            reload,
            address,
            notice,
            info,
            palette_btn,
        });

        self.apply_tab_layout();
        // Restore the last session (lazily) + any URLs from the command line.
        let session = Session::load(&self.data_dir);
        let cli: Vec<String> = std::env::args()
            .skip(1)
            .filter(|a| !a.starts_with('-'))
            .map(|a| omnibox::classify(&a).to_url())
            .collect();
        let titles = session.titles;
        let restored: Vec<(String, String)> = session
            .urls
            .into_iter()
            .enumerate()
            .map(|(i, u)| (u, titles.get(i).cloned().unwrap_or_default()))
            .filter(|(u, _)| !is_start_page(u))
            .collect();
        let urls: Vec<String> = restored.iter().map(|(u, _)| u.clone()).collect();
        if !urls.is_empty() {
            let active = session.active.min(urls.len() - 1);
            let mut ids = Vec::new();
            for (u, title) in restored {
                let id = self.add_tab(u, self.tabs.len());
                if let Some(t) = self.tab_mut(id) {
                    t.title = title;
                }
                self.sync_favicon(id);
                self.refresh_tab(id);
                self.mru.push(id);
                ids.push(id);
            }
            if cli.is_empty() {
                self.activate(ids[active]);
            }
        }
        for url in &cli {
            self.open_tab(url.clone(), true);
        }
        if self.tabs.is_empty() {
            self.open_tab(self.start_url(), true);
        }

        match session.bounds {
            Some([x, y, width, height]) if width >= 520 && height >= 360 => {
                window.set_bounds(Some(&Rect { x, y, width, height }));
            }
            _ => window.center_window(Some(&Size { width: 1280, height: 820 })),
        }
        window.show();
        if let Some(c) = &self.chrome {
            c.paint_static();
        }
        if self.config.check_for_updates {
            crate::update::check_daily(&self.data_dir);
        }
        super::schedule_repaint();
        super::schedule_tick();
        self.relayout();
        self.focus_page();
    }

    pub(super) fn relayout(&mut self) {
        // Keep docked DevTools within the window after resizes.
        if let Some(w) = &self.window {
            let ww = w.bounds().width;
            let dw = DEVTOOLS_W.get();
            let clamped = dw.min((ww - 320).max(280));
            if clamped != dw {
                DEVTOOLS_W.set(clamped);
            }
        }
        self.refresh_devtools_pane();
        self.update_tab_widths();
        self.update_drag_regions();
        self.place_palette();
        self.place_prompt();
    }

    /// The whole top bar drags the window (tabs live on their own row).
    fn update_drag_regions(&self) {
        let Some(window) = &self.window else { return };
        if self.fullscreen {
            return;
        }
        let width = window.bounds().width;
        let regions = vec![DraggableRegion {
            bounds: Rect { x: 0, y: 0, width, height: TITLEBAR_H },
            draggable: 1,
        }];
        window.set_draggable_regions(Some(&regions));
        super::DRAG_REGIONS.with(|r| {
            *r.borrow_mut() = regions.iter().map(|d| (d.bounds.x, d.bounds.y, d.bounds.width, d.bounds.height, d.draggable)).collect()
        });
    }

    pub(super) fn focus_page(&self) {
        if let Some(v) = self.active_tab().and_then(|t| t.view.as_ref()) {
            v.request_focus();
        }
    }

    pub(super) fn on_page_focused(&mut self, bid: i32) {
        // Clicking into the page dismisses the palette. Chromium also echoes
        // a focus event right after the shortcut that opened it; ignore that.
        let is_active = self.active_tab().and_then(|t| t.browser_id()) == Some(bid);
        let Some(p) = self.palette.as_ref().filter(|p| p.open) else { return };
        if !is_active {
            return;
        }
        let find = p.mode == PaletteMode::Find;
        if find && p.find_at.elapsed().as_millis() < 800 {
            // Starting a search can hand focus to the page: take it back so
            // ↩ keeps stepping through matches.
            p.input.request_focus();
        } else if find {
            // Clicking the page keeps the find bar open (esc closes it).
        } else if p.opened_at.elapsed().as_millis() > 400 {
            self.close_palette(false);
        } else {
            // The page (or its autofocus script) grabbed focus right after
            // the palette opened: give it back so typing lands in the palette.
            p.input.request_focus();
        }
    }

    /// Status line + top bar + window title for the active tab. Called on
    /// every page event; views are only touched when the result changed.
    pub(super) fn refresh_status(&self) {
        let Some(c) = &self.chrome else { return };
        let Some(t) = self.active_tab() else { return };
        let (address, address_color) = if !self.hover.is_empty() {
            (self.hover.clone(), TEXT_MUTED)
        } else if let Some((code, text, url)) = &t.load_error {
            (format!("{}  ✗ {text} ({code})", status_url(url)), WARN)
        } else if t.url.is_empty() || is_start_page(&t.url) {
            ("enter address or search".to_string(), TEXT_FAINT)
        } else if is_insecure(&t.url) {
            (format!("⚠ not secure  {}", status_url(&t.url)), WARN)
        } else {
            (status_url(&t.url), TEXT_MUTED)
        };
        // Load readout: a progress bar while loading, then how long it took.
        // (Both come free with events Chromium already sends.)
        let mut info = Vec::new();
        if t.loading {
            info.push(super::run::progress_bar(t.progress));
        } else if let Some(ms) = t.load_ms.filter(|_| !is_start_page(&t.url)) {
            info.push(super::run::human_ms(ms));
        }
        if let Some(v) = &self.update {
            info.push(format!("↑ {v}"));
        }
        if self.bookmarks.contains(&t.url) {
            info.push("★".to_string());
        }
        if t.cache_disabled {
            info.push("cache off".to_string());
        }
        if let Some(h) = self.active_host() {
            let zoom = (1.2f64.powf(h.zoom_level()) * 100.0).round() as i32;
            if zoom != 100 {
                info.push(format!("{zoom}%"));
            }
        }
        let n = self.tabs.len();
        info.push(format!("{n} tab{}", if n == 1 { "" } else { "s" }));
        let look = StatusLook {
            can_back: t.can_back,
            can_forward: t.can_forward,
            loading: t.loading,
            address: palette::truncate(&address, 200),
            address_color,
            notice: palette::truncate(&self.notice, 70),
            info: info.join("  ·  "),
            title: if is_start_page(&t.url) { "Dim".to_string() } else { t.display_title() },
        };
        if c.shown_status.borrow().as_ref() == Some(&look) {
            return;
        }
        let dim = |b: &LabelButton, enabled: bool| {
            b.set_enabled_text_colors(if enabled { TEXT_MUTED } else { TEXT_FAINT });
        };
        dim(&c.back, look.can_back);
        dim(&c.forward, look.can_forward);
        c.reload.set_text(Some(&cs(if look.loading { "✕" } else { "↻" })));
        c.reload.set_tooltip_text(Some(&cs(if look.loading { "Stop (⌘.)" } else { "Reload (⌘R)" })));
        c.address.set_text(Some(&cs(&look.address)));
        c.address.set_enabled_text_colors(look.address_color);
        c.notice.set_text(Some(&cs(&look.notice)));
        c.info.set_text(Some(&cs(&look.info)));
        c.status.layout();
        c.title_label.set_text(Some(&cs(&palette::truncate(&look.title, 120))));
        if let Some(w) = &self.window {
            let title = if look.title == "Dim" { look.title.clone() } else { format!("{} — Dim", look.title) };
            w.set_title(Some(&cs(&title)));
        }
        c.shown_status.replace(Some(look));
    }

    pub(super) fn refresh_progress(&self) {
        let Some(c) = &self.chrome else { return };
        let Some(t) = self.active_tab() else { return };
        let p = if t.loading { (t.progress.clamp(0.05, 1.0) * 1000.0) as i32 } else { 0 };
        let bar = if t.loading && p < 1000 { p } else { 0 };
        if c.shown_progress.replace(bar) == bar {
            return;
        }
        c.progress_layout.set_flex_for_view(Some(&mut c.progress_bar.view()), bar);
        c.progress_layout.set_flex_for_view(Some(&mut c.progress_rest.view()), 1000 - bar);
        c.progress_bar.set_visible((bar > 0) as i32);
        c.progress.layout();
    }

    pub(super) fn set_fullscreen(&mut self, on: bool) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        super::PAGE_FULLSCREEN.set(on);
        if let Some(c) = &self.chrome {
            for p in [&c.titlebar, &c.title_rule, &c.progress, &c.status_rule, &c.status] {
                p.set_visible((!on) as i32);
            }
        }
        self.apply_tab_layout();
        if let Some(w) = &self.window {
            if (w.is_fullscreen() != 0) != on {
                w.set_fullscreen(on as i32);
            }
            w.layout();
        }
        if !on {
            self.relayout();
        }
    }

    pub(super) fn status_button(&mut self, b: StatusButton) {
        match b {
            StatusButton::Back => self.run(Command::Back),
            StatusButton::Forward => self.run(Command::Forward),
            StatusButton::ReloadOrStop => {
                let loading = self.active_tab().is_some_and(|t| t.loading);
                self.run(if loading { Command::Stop } else { Command::Reload });
            }
            StatusButton::Address => self.open_palette(PaletteMode::Navigate),
            StatusButton::Palette => self.open_palette(PaletteMode::All),
        }
    }

    pub(super) fn save_session(&self) {
        let kept: Vec<&super::Tab> = self.tabs.iter().filter(|t| !is_start_page(&t.url)).collect();
        let active = kept.iter().position(|t| Some(t.id) == self.active).unwrap_or(0);
        let urls: Vec<String> = kept.iter().map(|t| t.url.clone()).collect();
        let titles: Vec<String> = kept.iter().map(|t| t.title.clone()).collect();
        let bounds = self
            .window
            .as_ref()
            .filter(|w| w.is_fullscreen() == 0 && w.is_minimized() == 0)
            .map(|w| {
                let b = w.bounds();
                [b.x, b.y, b.width, b.height]
            });
        Session { urls, titles, active, bounds }.save(&self.data_dir);
    }
}
