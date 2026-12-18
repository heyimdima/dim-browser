//! The command palette overlay: ⌘K (everything), ⌘L (address), ⌘T (new tab)
//! and ⌘F (find in page). One persistent overlay, re-filled per keystroke.

use super::{Dim, cs, now, us, views::*};
use crate::{
    commands::{self, Command, PaletteMode},
    palette::{self, TabInfo},
    theme::*,
};
use cef::*;
use std::time::Instant;

pub(super) struct PaletteRow {
    pub panel: Panel,
    pub icon: LabelButton,
    pub main: LabelButton,
    pub detail: LabelButton,
}

pub(super) struct PaletteUi {
    pub controller: OverlayController,
    pub inner: Panel,
    pub frame: Panel,
    pub gap: Panel,
    pub rule: Panel,
    pub input: Textfield,
    pub rows: Vec<PaletteRow>,
    pub footer: Panel,
    pub footer_keys: LabelButton,
    pub footer_mode: LabelButton,
    pub items: Vec<palette::Item>,
    pub selected: usize,
    pub mode: PaletteMode,
    pub open: bool,
    pub opened_at: Instant,
    /// When a find was last started (find can bounce focus to the page).
    pub find_at: Instant,
    pub last_find: String,
}

impl Dim {
    pub(super) fn build_palette(window: &Window) -> PaletteUi {
        // A 1px frame (outer) around the content (inner): overlays can't have
        // shadows or rounded corners, so the frame is what separates the
        // palette from dark pages.
        let frame = panel_create(None).expect("palette frame");
        frame.set_background_color(FRAME);
        box_layout(&frame, false, AxisAlignment::STRETCH, 0, insets(1, 1, 1, 1));
        let panel = panel_create(None).expect("palette");
        panel.set_background_color(ELEVATED);
        box_layout(
            &panel,
            false,
            AxisAlignment::STRETCH,
            0,
            insets(PALETTE_PAD, PALETTE_PAD, 0, PALETTE_PAD),
        );
        add(&frame, &panel);
        let inner_w = PALETTE_W - 2 - 2 * PALETTE_PAD;
        let input = textfield_create(Some(&mut PaletteInputDelegate::new())).expect("palette input");
        input.set_font_list(Some(&cs(FONT_PALETTE_INPUT)));
        input.set_background_color(ELEVATED);
        add(&panel, &input);
        let gap = panel_create(Some(&mut SizedPanel::new(inner_w, 4, false))).expect("gap");
        gap.set_background_color(ELEVATED);
        add(&panel, &gap);
        // Row = [icon + title ........ detail]: real layout, so the system
        // font (with proper ⌘ ⇧ ↩\u{FE0E} glyphs) can be used and details still line
        // up on the right.
        let rows = (0..PALETTE_ROWS)
            .map(|i| {
                let row = panel_create(Some(&mut SizedPanel::new(inner_w, PALETTE_ROW_H, false))).expect("row");
                let rl = box_layout(&row, true, AxisAlignment::CENTER, 6, insets(0, 2, 0, 8)).expect("row layout");
                // Fixed-width icon column so titles line up.
                let icon = label_button(&mut RowDelegate::new(i), "", FONT_PALETTE_ROW);
                icon.set_horizontal_alignment(HorizontalAlignment::CENTER);
                icon.set_insets(Some(&insets(0, 0, 0, 0)));
                let isz = Size { width: 22, height: PALETTE_ROW_H };
                icon.set_minimum_size(Some(&isz));
                icon.set_maximum_size(Some(&isz));
                let main = label_button(&mut RowDelegate::new(i), "", FONT_PALETTE_ROW);
                main.set_insets(Some(&insets(0, 0, 0, 0)));
                main.set_horizontal_alignment(HorizontalAlignment::LEFT);
                main.set_minimum_size(Some(&Size { width: 10, height: PALETTE_ROW_H }));
                let detail = label_button(&mut RowDelegate::new(i), "", FONT);
                detail.set_horizontal_alignment(HorizontalAlignment::RIGHT);
                detail.set_insets(Some(&insets(0, 0, 0, 0)));
                add(&row, &icon);
                add(&row, &main);
                add(&row, &detail);
                rl.set_flex_for_view(Some(&mut main.view()), 1);
                row.set_visible(0);
                add(&panel, &row);
                PaletteRow { panel: row, icon, main, detail }
            })
            .collect();
        let rule = panel_create(Some(&mut SizedPanel::new(inner_w, 1, false))).expect("rule");
        rule.set_background_color(BORDER);
        add(&panel, &rule);
        // Footer = [key hints ........ mode / match count]
        let footer = panel_create(Some(&mut SizedPanel::new(inner_w, PALETTE_FOOTER_H, false))).expect("footer");
        let fl = box_layout(&footer, true, AxisAlignment::CENTER, 8, insets(0, 2, 0, 8)).expect("footer layout");
        let footer_keys = label_button(&mut InertDelegate::new(), "", FONT_HINT);
        footer_keys.set_horizontal_alignment(HorizontalAlignment::LEFT);
        let footer_mode = label_button(&mut InertDelegate::new(), "", FONT_HINT);
        footer_mode.set_horizontal_alignment(HorizontalAlignment::RIGHT);
        footer_mode.set_insets(Some(&insets(0, 0, 0, 0)));
        add(&footer, &footer_keys);
        add(&footer, &footer_mode);
        fl.set_flex_for_view(Some(&mut footer_keys.view()), 1);
        add(&panel, &footer);
        let inner = panel;
        let panel = frame.clone();
        let controller = window
            .add_overlay_view(Some(&mut panel.view()), DockingMode::CUSTOM, 1)
            .expect("overlay");
        controller.set_visible(0);
        PaletteUi {
            controller,
            inner,
            frame,
            gap,
            rule,
            input,
            rows,
            footer,
            footer_keys,
            footer_mode,
            items: Vec::new(),
            selected: 0,
            mode: PaletteMode::All,
            open: false,
            opened_at: Instant::now(),
            find_at: Instant::now(),
            last_find: String::new(),
        }
    }

    pub(super) fn open_palette(&mut self, mode: PaletteMode) {
        let url = self.active_tab().map(|t| t.url.clone()).unwrap_or_default();
        let Some(p) = self.palette.as_mut() else { return };
        // Pressing the same shortcut again closes it (toggle, like Zed).
        if p.open && p.mode == mode {
            self.close_palette(true);
            return;
        }
        if p.open && p.mode == PaletteMode::Find {
            if let Some(h) = self.active_host() {
                h.stop_finding(1);
            }
        }
        let Some(p) = self.palette.as_mut() else { return };
        p.mode = mode;
        p.selected = 0;
        let (text, placeholder) = match mode {
            PaletteMode::All => (String::new(), "> tabs, commands, history, url…"),
            PaletteMode::Navigate => (
                if is_start_page(&url) { String::new() } else { url },
                "url, search, or :port",
            ),
            PaletteMode::NewTab => (String::new(), "new tab — url, search, or :port"),
            PaletteMode::Find => (p.last_find.clone(), "find in page"),
        };
        // Attaching the overlay re-themes it and drops colors set at build
        // time, so paint the palette's own surfaces on every open.
        p.frame.set_background_color(FRAME);
        p.inner.set_background_color(ELEVATED);
        p.gap.set_background_color(ELEVATED);
        p.rule.set_background_color(BORDER);
        p.footer.set_background_color(ELEVATED);
        p.input.set_background_color(ELEVATED);
        p.input.set_text(Some(&cs(&text)));
        p.input.set_placeholder_text(Some(&cs(placeholder)));
        p.input.select_all(0);
        p.open = true;
        p.opened_at = Instant::now();
        self.find = None;
        p.controller.set_visible(1);
        self.refresh_palette();
        if let Some(p) = &self.palette {
            p.input.request_focus();
        }
        if mode == PaletteMode::Find && !text.is_empty() {
            self.run_find(&text, true, false);
        }
    }

    pub(super) fn close_palette(&mut self, refocus: bool) {
        let Some(p) = self.palette.as_mut() else { return };
        if !p.open {
            return;
        }
        p.open = false;
        p.controller.set_visible(0);
        if p.mode == PaletteMode::Find {
            if let Some(h) = self.active_host() {
                // Keep the current match selected, like every other browser.
                h.stop_finding(0);
            }
            self.find = None;
        }
        if refocus {
            self.focus_page();
        }
    }

    fn run_find(&mut self, text: &str, forward: bool, next: bool) {
        let Some(h) = self.active_host() else { return };
        if text.is_empty() {
            h.stop_finding(1);
            self.find = None;
            self.refresh_find_hint();
            return;
        }
        if !next {
            h.stop_finding(1);
        }
        if let Some(p) = self.palette.as_mut() {
            p.find_at = Instant::now();
        }
        // find_next must be true or Chromium never activates/scrolls.
        h.find(Some(&cs(text)), forward as i32, 0, 1);
    }

    pub(super) fn palette_input(&mut self) {
        let Some(p) = self.palette.as_mut() else { return };
        p.selected = 0;
        if p.mode == PaletteMode::Find {
            let text = us(&p.input.text());
            p.last_find = text.clone();
            self.run_find(&text, true, false);
        }
        self.refresh_palette();
    }

    pub(super) fn refresh_palette(&mut self) {
        let tabs: Vec<TabInfo> = self
            .mru
            .iter()
            .filter_map(|id| self.tab(*id))
            .map(|t| TabInfo {
                id: t.id,
                title: &t.title,
                url: if is_start_page(&t.url) { "" } else { &t.url },
            })
            .collect();
        let Some(p) = self.palette.as_ref() else { return };
        let text = us(&p.input.text());
        let src = palette::Sources {
            tabs: &tabs,
            history: self.history.entries(),
            bookmarks: self.bookmarks.items(),
            downloads: &self.downloads,
        };
        let items = palette::build(p.mode, &text, &src, PALETTE_ROWS, now());
        let p = self.palette.as_mut().expect("palette");
        p.items = items;
        p.selected = p.selected.min(p.items.len().saturating_sub(1));
        for (i, row) in p.rows.iter().enumerate() {
            match p.items.get(i) {
                Some(item) => {
                    let sel = i == p.selected;
                    let bg = if sel { SELECTED } else { ELEVATED };
                    row.icon.set_text(Some(&cs(item.icon())));
                    row.icon.set_enabled_text_colors(TEXT_FAINT);
                    row.main.set_text(Some(&cs(&palette::truncate(&item.title, 70))));
                    row.detail.set_text(Some(&cs(&palette::truncate(&item.detail, 44))));
                    for v in [&row.icon, &row.main, &row.detail] {
                        v.set_background_color(bg);
                        v.set_text_color(ButtonState::HOVERED, TEXT);
                    }
                    row.panel.set_background_color(bg);
                    row.main.set_enabled_text_colors(if sel { TEXT } else { TEXT_MUTED });
                    row.detail.set_enabled_text_colors(if sel { TEXT_MUTED } else { TEXT_FAINT });
                    row.panel.set_visible(1);
                    row.panel.invalidate_layout();
                    row.panel.layout();
                }
                None => row.panel.set_visible(0),
            }
        }
        self.refresh_find_hint();
    }

    /// Footer: key hints on the left, mode (or find count) on the right.
    pub(super) fn refresh_find_hint(&mut self) {
        let find = self.find;
        let Some(p) = self.palette.as_ref().filter(|p| p.open) else { return };
        let text = us(&p.input.text());
        let (left, right, warn) = match p.mode {
            PaletteMode::Find => {
                let count = match find {
                    _ if text.is_empty() => String::new(),
                    Some((_, 0)) => "no matches".to_string(),
                    Some((i, n)) => format!("{i} of {n}"),
                    None => "…".to_string(),
                };
                ("↩\u{FE0E} next    ⇧↩\u{FE0E} previous    esc close", count, find == Some((0, 0)) && !text.is_empty())
            }
            PaletteMode::All => ("↑↓ select    ↩\u{FE0E} open    ⌘↩\u{FE0E} new tab    esc close", "commands".to_string(), false),
            PaletteMode::Navigate => ("↩\u{FE0E} go    ⌘↩\u{FE0E} new tab    esc close", "go to".to_string(), false),
            PaletteMode::NewTab => ("↩\u{FE0E} open    esc close", "new tab".to_string(), false),
        };
        p.footer_keys.set_text(Some(&cs(left)));
        p.footer_mode.set_text(Some(&cs(&right)));
        p.footer_keys.set_enabled_text_colors(TEXT_FAINT);
        p.footer_mode.set_enabled_text_colors(if warn { WARN } else { TEXT_MUTED });
        for v in [&p.footer_keys, &p.footer_mode] {
            v.set_background_color(ELEVATED);
        }
        p.footer.invalidate_layout();
        p.footer.layout();
        self.place_palette();
    }

    pub(super) fn place_palette(&self) {
        let (Some(p), Some(w)) = (&self.palette, &self.window) else { return };
        if !p.open {
            return;
        }
        let ww = w.bounds().width;
        let width = PALETTE_W.min(ww - 32);
        // Height from the layout itself (asking the nested panels for their
        // preferred size after rows come and go is unreliable).
        let rows = p.rows.iter().filter(|r| r.panel.is_visible() != 0).count() as i32;
        let h = 2 + PALETTE_PAD + PALETTE_INPUT_H + 4 + rows * PALETTE_ROW_H + 1 + PALETTE_FOOTER_H;
        p.controller.set_bounds(Some(&Rect { x: (ww - width) / 2, y: PALETTE_TOP, width, height: h }));
    }

    pub(super) fn palette_key(&mut self, code: i32, modifiers: u32) {
        let Some(p) = self.palette.as_mut() else { return };
        let shift = modifiers & commands::SHIFT != 0;
        let n = p.items.len().max(1);
        let down = code == commands::VK_DOWN || (code == commands::VK_TAB && !shift) || code == b'N' as i32;
        let up = code == commands::VK_UP || (code == commands::VK_TAB && shift) || code == b'P' as i32;
        match code {
            commands::VK_ESCAPE => self.close_palette(true),
            commands::VK_RETURN if p.mode == PaletteMode::Find => {
                let text = us(&p.input.text());
                self.run_find(&text, !shift, true);
            }
            commands::VK_RETURN => {
                let sel = p.selected;
                self.palette_activate(sel, modifiers);
            }
            _ if p.mode == PaletteMode::Find => {}
            _ if down => {
                p.selected = (p.selected + 1) % n;
                self.refresh_palette();
            }
            _ if up => {
                p.selected = (p.selected + n - 1) % n;
                self.refresh_palette();
            }
            _ => {}
        }
    }

    pub(super) fn palette_activate(&mut self, index: usize, modifiers: u32) {
        let Some(p) = self.palette.as_ref() else { return };
        if p.mode == PaletteMode::Find {
            return;
        }
        let Some(item) = p.items.get(index).cloned() else { return };
        let mode = p.mode;
        let cmd_held = modifiers & (commands::CMD | commands::CTRL) != 0;
        self.close_palette(false);
        match item.action {
            palette::Action::Command(c) => {
                if !matches!(c, Command::Palette(_)) {
                    self.focus_page();
                }
                self.run(c);
            }
            palette::Action::SwitchTab(id) => self.activate(id),
            palette::Action::Reveal(path) => {
                super::run::open_with_system(&["-R", &path]);
                self.focus_page();
            }
            palette::Action::Open(url) => {
                let on_blank = self.active_tab().is_none_or(|t| is_start_page(&t.url) || t.url.is_empty());
                let new_tab = match mode {
                    PaletteMode::Navigate => cmd_held,
                    PaletteMode::NewTab => !on_blank || cmd_held,
                    _ => !on_blank || cmd_held,
                };
                self.navigate(&url, new_tab);
            }
        }
    }

    pub(super) fn navigate(&mut self, url: &str, new_tab: bool) {
        match self.active_browser().and_then(|b| b.main_frame()) {
            Some(frame) if !new_tab => {
                if let Some(t) = self.active.and_then(|a| self.tab_mut(a)) {
                    // Show the target immediately; Chromium confirms it later.
                    t.url = url.to_string();
                    t.load_error = None;
                }
                frame.load_url(Some(&cs(url)));
                if let Some(id) = self.active {
                    self.refresh_tab(id);
                }
                self.focus_page();
            }
            _ => {
                self.open_tab(url.to_string(), true);
            }
        }
    }
}
