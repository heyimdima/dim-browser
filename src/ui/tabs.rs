//! Tabs: creation (lazy), activation, closing, the tab strip, favicons and
//! DevTools.

use super::{
    Dim, cs, trace,
    views::*,
};
use crate::{handlers::DimClient, handlers::FaviconCallback, omnibox, palette, theme::*};
use cef::*;

pub(super) struct Tab {
    pub id: u32,
    /// Created the first time the tab is shown, so restoring a big session
    /// costs nothing until you actually look at a tab.
    pub view: Option<BrowserView>,
    pub browser: Option<Browser>,
    pub panel: Panel,
    pub sep: Panel,
    pub body: Panel,
    pub row: Panel,
    pub indicator: Panel,
    pub title_btn: LabelButton,
    pub close_btn: LabelButton,
    pub icon_btn: LabelButton,
    pub slot: Panel,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub progress: f64,
    pub can_back: bool,
    pub can_forward: bool,
    pub load_error: Option<(i32, String, String)>,
    pub favicon_url: String,
    pub has_favicon: bool,
    /// Origin the shown icon belongs to.
    pub icon_origin: String,
    pub hover_title: bool,
    pub hover_close: bool,
    pub devtools: Option<BrowserView>,
    pub devtools_browser: Option<Browser>,
    pub devtools_reg: Option<Registration>,
    pub devtools_inspect: Option<Point>,
    pub cache_disabled: bool,
    /// When the tab was last shown (drives tab sleeping).
    pub last_active: std::time::Instant,
    /// What the tab's views currently show (see `refresh_tab`).
    pub look: std::cell::RefCell<Option<TabLook>>,
    // Load timing for the status line.
    pub load_started: Option<std::time::Instant>,
    pub load_ms: Option<u64>,
}

/// Everything a tab's views display; compared before repainting.
#[derive(PartialEq)]
pub(super) struct TabLook {
    title: String,
    glyph: Option<String>,
    slot: String,
    slot_color: u32,
    slot_chip: Option<u32>,
    slot_fits: bool,
    fg: u32,
    bg: u32,
    indicator: bool,
    tooltip: String,
    width: i32,
}

impl Tab {
    pub fn browser_id(&self) -> Option<i32> {
        self.browser.as_ref().map(|b| b.identifier())
    }

    pub fn display_title(&self) -> String {
        if !self.title.is_empty() && !is_start_page(&self.title) && self.title != self.url {
            self.title.clone()
        } else if is_start_page(&self.url) {
            "dim".to_string()
        } else if self.url.is_empty() {
            "New Tab".to_string()
        } else {
            omnibox::display_url(&self.url)
        }
    }
}

impl Dim {
    /// Create a tab (button + lazy content) at `at` without activating it.
    pub(super) fn add_tab(&mut self, url: String, at: usize) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        // Tab = |hairline| [ icon · title (centered) · ⌘N or × ] over a 2px
        // indicator (accent when active). The favicon never moves; the right
        // slot shows the ⌘N shortcut and turns into × on hover/active.
        let panel = panel_create(Some(&mut TabPanelDelegate::new())).expect("tab panel");
        let outer = box_layout(&panel, true, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("tab layout");
        let sep = panel_create(Some(&mut SizedPanel::new(1, TAB_H, false))).expect("separator");
        let body = panel_create(None).expect("tab body");
        let bl = box_layout(&body, false, AxisAlignment::STRETCH, 0, insets(0, 0, 0, 0)).expect("body layout");
        let row = panel_create(None).expect("tab row");
        let layout = box_layout(&row, true, AxisAlignment::CENTER, 0, insets(0, 6, 0, 5)).expect("row layout");
        let icon_btn = label_button(&mut TabTitleDelegate::new(id), "", FONT_SMALL);
        icon_btn.set_horizontal_alignment(HorizontalAlignment::CENTER);
        let is = Size { width: TAB_ICON_W, height: 20 };
        icon_btn.set_minimum_size(Some(&is));
        icon_btn.set_maximum_size(Some(&is));
        // No built-in padding, or the 16px favicon gets cropped.
        icon_btn.set_insets(Some(&insets(0, 0, 0, 0)));
        let title_btn = label_button(&mut TabTitleDelegate::new(id), "", FONT);
        title_btn.set_horizontal_alignment(HorizontalAlignment::CENTER);
        title_btn.set_minimum_size(Some(&Size { width: 10, height: TAB_H - TAB_INDICATOR_H }));
        let close_btn = glyph_button(&mut TabCloseDelegate::new(id), " ", TAB_SLOT_W, TAB_CLOSE_BOX);
        close_btn.set_font_list(Some(&cs(FONT_HINT)));
        // No built-in padding: the × must fit its small square chip.
        close_btn.set_insets(Some(&insets(0, 0, 0, 0)));
        // Fixed-width right slot: the hint and the × chip swap inside it, so
        // the title never shifts on hover.
        let slot = panel_create(Some(&mut SizedPanel::new(TAB_SLOT_W, TAB_CLOSE_BOX, false))).expect("slot");
        slot.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            main_axis_alignment: AxisAlignment::END,
            cross_axis_alignment: AxisAlignment::CENTER,
            ..Default::default()
        }));
        add(&slot, &close_btn);
        add(&row, &icon_btn);
        add(&row, &title_btn);
        add(&row, &slot);
        layout.set_flex_for_view(Some(&mut title_btn.view()), 1);
        let indicator = panel_create(Some(&mut SizedPanel::new(1, TAB_INDICATOR_H, false))).expect("indicator");
        add(&body, &row);
        add(&body, &indicator);
        bl.set_flex_for_view(Some(&mut row.view()), 1);
        add(&panel, &sep);
        add(&panel, &body);
        outer.set_flex_for_view(Some(&mut body.view()), 1);
        if let Some(strip) = self.strip() {
            strip.add_child_view_at(Some(&mut panel.view()), at as i32);
        }
        self.tabs.insert(at, Tab {
            id,
            view: None,
            browser: None,
            panel,
            sep,
            body,
            row,
            indicator,
            title_btn,
            close_btn,
            slot,
            icon_btn,
            title: String::new(),
            url,
            loading: false,
            progress: 0.0,
            can_back: false,
            can_forward: false,
            load_error: None,
            favicon_url: String::new(),
            has_favicon: false,
            icon_origin: String::new(),
            hover_title: false,
            hover_close: false,
            devtools: None,
            devtools_browser: None,
            devtools_reg: None,
            devtools_inspect: None,
            cache_disabled: false,
            last_active: std::time::Instant::now(),
            look: std::cell::RefCell::new(None),
            load_started: None,
            load_ms: None,
        });
        if let Some(t) = self.tab(id) {
            self.style_tab(t);
        }
        self.refresh_tab(id);
        id
    }

    pub(super) fn open_tab(&mut self, url: String, activate: bool) -> u32 {
        // Background tabs go right after the current one, in the order they
        // were opened (like Chrome).
        let at = match (activate, self.active.and_then(|a| self.index_of(a))) {
            (false, Some(i)) => {
                let after = self
                    .last_bg_open
                    .filter(|(from, _)| Some(*from) == self.active)
                    .and_then(|(_, prev)| self.index_of(prev));
                after.map_or(i + 1, |p| p + 1)
            }
            _ => self.tabs.len(),
        };
        let id = self.add_tab(url, at);
        self.session_dirty = true;
        self.last_bg_open = match (activate, self.active) {
            (false, Some(from)) => Some((from, id)),
            _ => None,
        };
        if activate || self.active.is_none() {
            self.activate(id);
        } else {
            self.mru.push(id);
            // Background tabs start loading right away.
            self.ensure_view(id);
            self.refresh_status();
        }
        self.relayout();
        // Positions shifted: ⌘N hints follow.
        self.refresh_all_tabs();
        id
    }

    fn ensure_view(&mut self, id: u32) {
        let Some(i) = self.index_of(id) else { return };
        if self.tabs[i].view.is_some() {
            return;
        }
        let settings = BrowserSettings {
            background_color: BG,
            ..Default::default()
        };
        let mut client = Some(DimClient::new());
        let view = browser_view_create(
            client.as_mut(),
            Some(&cs(&self.tabs[i].url)),
            Some(&settings),
            None,
            None,
            Some(&mut DimBrowserViewDelegate::new(Some(id), None)),
        );
        if let (Some(v), Some(c)) = (&view, &self.chrome) {
            v.set_visible((self.active == Some(id)) as i32);
            add(&c.content, v);
        }
        self.tabs[i].view = view;
    }

    pub(super) fn activate(&mut self, id: u32) {
        if self.index_of(id).is_none() {
            return;
        }
        self.ensure_view(id);
        let prev = self.active.replace(id);
        let now = std::time::Instant::now();
        for t in self.tabs.iter_mut().filter(|t| t.id == id || Some(t.id) == prev) {
            t.last_active = now;
        }
        // Show + focus the new view before hiding the old one, so Chromium
        // doesn't bounce focus around.
        if let Some(v) = self.tab(id).and_then(|t| t.view.clone()) {
            v.set_visible(1);
            if !self.palette_open() {
                v.request_focus();
            }
        }
        for t in &self.tabs {
            if let (Some(v), true) = (&t.view, t.id != id) {
                v.set_visible(0);
            }
        }
        self.mru.retain(|&m| m != id);
        self.mru.insert(0, id);
        self.session_dirty = true;
        if let Some(c) = &self.chrome {
            c.content.layout();
        }
        // Keep the start page's "recent" list current.
        if let Some(t) = self.tab(id).filter(|t| is_start_page(&t.url)) {
            let fresh = self.start_url();
            if fresh != t.url {
                if let Some(f) = t.browser.as_ref().and_then(|b| b.main_frame()) {
                    f.load_url(Some(&cs(&fresh)));
                }
            }
        }
        if let Some(p) = prev.filter(|&p| p != id) {
            self.refresh_tab(p);
        }
        self.hover.clear();
        self.find = None;
        self.refresh_tab(id);
        self.refresh_devtools_pane();
        self.refresh_progress();
    }

    pub(super) fn close_tab(&mut self, id: u32) {
        let Some(i) = self.index_of(id) else { return };
        let url = self.tabs[i].url.clone();
        if !is_start_page(&url) && !url.is_empty() {
            self.recently_closed.push(url);
        }
        if self.active == Some(id) {
            // Like Zed: go back to the tab you were on before.
            let next = self.mru.iter().copied().find(|&m| m != id && self.index_of(m).is_some());
            match next {
                Some(n) => self.activate(n),
                None => {
                    self.open_tab(self.start_url(), true);
                }
            }
        }
        // Dropping the last reference to a BrowserView closes its browser
        // synchronously; that's more reliable than close_browser + DoClose.
        self.detach_tab(id);
    }

    pub(super) fn on_browser_created(&mut self, tab: u32, browser: Browser) {
        let active = self.active;
        match self.tab_mut(tab) {
            Some(t) => {
                t.load_started.get_or_insert_with(std::time::Instant::now);
                t.browser = Some(browser);
                if active == Some(tab) && !self.palette_open() {
                    // Focus requested before the browser existed can be lost.
                    self.focus_page();
                }
                self.refresh_status();
            }
            None => {
                // Tab was closed before its browser finished creating.
                if let Some(h) = browser.host() {
                    h.close_browser(1);
                }
            }
        }
    }

    pub(super) fn on_do_close(&mut self, bid: i32) {
        if let Some(id) = self.tab_by_browser(bid).map(|t| t.id) {
            self.detach_tab(id);
        } else if let Some(id) = self
            .tabs
            .iter()
            .find(|t| t.devtools_browser.as_ref().map(|b| b.identifier()) == Some(bid))
            .map(|t| t.id)
        {
            self.close_devtools(id);
        }
    }

    /// Remove a tab's views; dropping the BrowserView destroys the browser.
    pub(super) fn detach_tab(&mut self, id: u32) {
        let Some(i) = self.index_of(id) else { return };
        trace!("[dim] detach tab {id}");
        if let Some(bid) = self.tabs[i].browser_id() {
            self.drop_prompts_for(bid);
        }
        if self.tabs[i].devtools.is_some() {
            self.close_devtools(id);
        }
        let Some(i) = self.index_of(id) else { return };
        let tab = self.tabs.remove(i);
        if let Some(c) = &self.chrome {
            let strip = if c.tabs_in_sidebar.get() { &c.sidestrip } else { &c.tabstrip };
            strip.remove_child_view(Some(&mut tab.panel.view()));
            if let Some(v) = &tab.view {
                c.content.remove_child_view(Some(&mut v.view()));
            }
        }
        self.mru.retain(|&m| m != id);
        if self.active == Some(id) {
            self.active = None;
            if let (Some(&n), false) = (self.mru.first(), self.quitting) {
                self.activate(n);
            }
        }
        drop(tab);
        if self.quitting {
            // Tearing everything down: no point re-laying-out each time.
            self.finish_quit_if_ready();
            return;
        }
        self.session_dirty = true;
        if self.tabs.is_empty() {
            // A page closed itself (window.close()): never leave an empty window.
            self.open_tab(self.start_url(), true);
            return;
        }
        self.refresh_devtools_pane();
        self.relayout();
        self.refresh_all_tabs();
        self.refresh_status();
    }

    /// Size tabs to share the strip, like a terminal's tab bar.
    pub(super) fn update_tab_widths(&mut self) {
        let (Some(c), Some(w)) = (&self.chrome, &self.window) else { return };
        let n = self.tabs.len().max(1) as i32;
        let (tw, strip) = if self.vertical_tabs() {
            // Sidebar rows are as wide as the sidebar.
            (SIDEBAR_W.get(), STRIP_W.get())
        } else {
            // Like Ghostty: tabs split the bar's width equally, then "+".
            let avail = w.bounds().width - TAB_PLUS_W - 2;
            if avail <= 0 {
                return;
            }
            let tw = (avail / n).max(TAB_MIN_W);
            (tw, (tw * n).min(avail.max(TAB_MIN_W)))
        };
        if tw == TAB_W.get() && strip == STRIP_W.get() {
            return;
        }
        TAB_W.set(tw);
        STRIP_W.set(strip);
        let bar = if self.vertical_tabs() { c.sidebar.clone() } else { c.tabbar.clone() };
        let strip_panel = if self.vertical_tabs() { c.sidestrip.clone() } else { c.tabstrip.clone() };
        // New labels first, then one layout pass (otherwise stale elided text
        // stays clipped).
        self.refresh_all_tabs();
        for t in &self.tabs {
            t.panel.invalidate_layout();
            t.row.invalidate_layout();
        }
        strip_panel.invalidate_layout();
        bar.invalidate_layout();
        bar.layout();
        for t in &self.tabs {
            t.row.layout();
        }
    }

    pub(super) fn refresh_all_tabs(&self) {
        for id in self.tabs.iter().map(|t| t.id).collect::<Vec<_>>() {
            self.refresh_tab(id);
        }
    }

    /// Bring a tab's views in line with its state. Computes the desired
    /// look first and touches the views only when it changed: page events
    /// (titles, loading, hover) arrive constantly and most change nothing.
    pub(super) fn refresh_tab(&self, id: u32) {
        let Some(t) = self.tab(id) else { return };
        let Some(index) = self.index_of(id) else { return };
        let active = self.active == Some(id);
        let hovered = t.hover_title || t.hover_close;
        let tw = TAB_W.get();
        let slot_fits = tw >= 70;
        // Right slot: × while hovered or active, otherwise the ⌘N shortcut.
        let slot = if !slot_fits {
            " ".to_string()
        } else if hovered || active {
            "×".to_string()
        } else {
            let h = tab_hint(index, self.tabs.len());
            if h.is_empty() { " ".to_string() } else { h }
        };
        let closes = slot == "×";
        let used = 1 + 10 + TAB_ICON_W + if slot_fits { TAB_SLOT_W } else { 0 };
        // ~6.5px per char at 12px system font.
        let chars = ((tw - used) / 7).max(0) as usize;
        let full_title = t.display_title();
        let look = TabLook {
            title: if tw >= 56 { palette::truncate(&full_title, chars) } else { String::new() },
            // Left slot: the favicon; until there is one, a loading ring or
            // the site's initial.
            glyph: (!t.has_favicon).then(|| {
                if t.loading {
                    "◌".to_string()
                } else {
                    full_title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()
                }
            }),
            fg: if active {
                TEXT
            } else if t.view.is_none() {
                TEXT_FAINT
            } else {
                TEXT_MUTED
            },
            bg: if active {
                TAB_ACTIVE
            } else if hovered {
                TAB_HOVER
            } else {
                SURFACE
            },
            indicator: active && !self.vertical_tabs(),
            slot_color: match (closes, t.hover_close) {
                (true, true) => TEXT,
                (true, false) => TEXT_MUTED,
                _ => TEXT_FAINT,
            },
            slot_chip: match (closes, t.hover_close) {
                (true, true) => Some(CHIP_HOVER),
                (true, false) => Some(CHIP),
                _ => None,
            },
            slot,
            slot_fits,
            tooltip: format!("{full_title}\n{}", t.url),
            width: tw,
        };
        if t.look.borrow().as_ref() != Some(&look) {
            self.paint_tab(t, &look, closes);
            t.look.replace(Some(look));
        }
        if active {
            self.refresh_status();
            self.refresh_progress();
        }
    }

    fn paint_tab(&self, t: &Tab, look: &TabLook, closes: bool) {
        let prev = t.look.borrow();
        let prev = prev.as_ref();
        t.title_btn.set_text(Some(&cs(&look.title)));
        if let Some(g) = &look.glyph {
            t.icon_btn.set_text(Some(&cs(g)));
        }
        t.title_btn.set_enabled_text_colors(look.fg);
        t.icon_btn.set_enabled_text_colors(TEXT_FAINT);
        t.sep.set_background_color(BORDER);
        tab_set_bg(t, look.bg, look.indicator, look.slot_chip);
        let mut relayout = false;
        if prev.map(|p| &p.slot) != Some(&look.slot) {
            // The ⌘N hint and the × occupy the very same square, centered:
            // on hover one simply replaces the other.
            t.close_btn.set_font_list(Some(&cs(if closes { FONT_CLOSE } else { FONT_HINT })));
            t.close_btn.set_text(Some(&cs(&look.slot)));
            // A label resized by new text only repaints after a layout.
            t.close_btn.invalidate_layout();
            relayout = true;
        }
        t.close_btn.set_enabled_text_colors(look.slot_color);
        t.close_btn.set_text_color(ButtonState::HOVERED, if closes { TEXT } else { look.slot_color });
        t.close_btn.set_tooltip_text(Some(&cs(if closes { "Close tab (⌘W)" } else { "" })));
        if prev.map(|p| p.slot_fits) != Some(look.slot_fits) {
            t.slot.set_visible(look.slot_fits as i32);
            t.row.invalidate_layout();
            t.row.layout();
        }
        if relayout {
            // Only the slot's inside changes; the row (and title) stay put.
            t.slot.invalidate_layout();
            t.slot.layout();
        }
        t.title_btn.set_tooltip_text(Some(&cs(&look.tooltip)));
    }

    pub(super) fn tab_hover(&mut self, id: u32, close_button: bool, on: bool) {
        if let Some(t) = self.tab_mut(id) {
            if close_button {
                t.hover_close = on;
            } else {
                t.hover_title = on;
            }
            self.refresh_tab(id);
        }
    }

    // -- favicons -------------------------------------------------------------

    /// The tab's address changed: if it is now on a different site, switch
    /// the icon immediately — from the cache when we've seen the site, else
    /// to the placeholder while its icon downloads. (Chromium doesn't always
    /// report favicons again on back/forward, so we can't wait for that.)
    pub(super) fn sync_favicon(&mut self, id: u32) {
        let Some(t) = self.tab(id) else { return };
        let origin = super::run::origin_of(&t.url).unwrap_or_default();
        if origin == t.icon_origin {
            return;
        }
        let host = t.browser.as_ref().and_then(|b| b.host());
        let mut cached = self.favicons.get(&origin).cloned();
        if cached.is_none() {
            // Seen in an earlier session: load it from disk once.
            if let Some(icon) = load_icon(&self.data_dir, &origin) {
                self.favicons.insert(origin.clone(), icon.clone());
                cached = Some(icon);
            }
        }
        let Some(t) = self.tab_mut(id) else { return };
        t.icon_origin = origin.clone();
        t.favicon_url.clear();
        match cached {
            Some(mut icon) => {
                t.icon_btn.set_text(Some(&cs("")));
                t.icon_btn.set_image(ButtonState::NORMAL, Some(&mut icon));
                t.has_favicon = true;
            }
            None => {
                t.icon_btn.set_image(ButtonState::NORMAL, None);
                t.has_favicon = false;
                // Start fetching the conventional icon right away; a
                // <link rel=icon> reported later replaces it.
                if let (Some(h), false) = (host, origin.is_empty()) {
                    let url = format!("{origin}/favicon.ico");
                    h.download_image(Some(&cs(&url)), 1, 32, 0, Some(&mut FaviconCallback::new(id)));
                }
            }
        }
        // The icon slot changed outside the look cache.
        t.look.replace(None);
    }

    /// Chromium reported the page's icon URLs.
    pub(super) fn load_favicon(&mut self, browser: i32, urls: Vec<String>) {
        let Some(url) = urls.into_iter().next() else { return };
        let Some(id) = self.tab_by_browser(browser).map(|t| t.id) else { return };
        self.sync_favicon(id);
        let Some(t) = self.tab_mut(id) else { return };
        if t.favicon_url == url {
            return;
        }
        t.favicon_url = url.clone();
        if let Some(h) = t.browser.as_ref().and_then(|b| b.host()) {
            h.download_image(Some(&cs(&url)), 1, 32, 0, Some(&mut FaviconCallback::new(id)));
        }
    }

    /// An icon finished downloading for `url`.
    pub(super) fn set_favicon(&mut self, id: u32, url: &str, image: Image) {
        let Some(t) = self.tab(id) else { return };
        if image.is_empty() != 0 {
            return;
        }
        // Stale answers: the tab moved to another site, or this is the
        // /favicon.ico guess and the page's real icon is already showing.
        let declared = url == t.favicon_url;
        let guess = !t.icon_origin.is_empty() && url == format!("{}/favicon.ico", t.icon_origin);
        if !(declared || (guess && t.favicon_url.is_empty() && !t.has_favicon)) {
            return;
        }
        let mut icon = normalize_icon(&image);
        t.icon_btn.set_text(Some(&cs("")));
        t.icon_btn.set_image(ButtonState::NORMAL, Some(&mut icon));
        let origin = t.icon_origin.clone();
        if !origin.is_empty() {
            save_icon(&self.data_dir, &origin, &icon);
            self.favicons.insert(origin, icon);
        }
        if let Some(t) = self.tab_mut(id) {
            t.has_favicon = true;
        }
        self.refresh_tab(id);
    }

    // -- sleeping ---------------------------------------------------------------

    /// Release a background tab's Chromium process; it reloads when shown.
    pub(super) fn sleep_tab(&mut self, id: u32) {
        if self.active == Some(id) {
            return;
        }
        let Some(t) = self.tab_mut(id) else { return };
        if t.view.is_none() || t.loading {
            return;
        }
        trace!("[dim] sleep tab {id}");
        if t.devtools.is_some() {
            return;
        }
        // Forget the browser first so its close isn't mistaken for the tab's.
        t.browser = None;
        t.progress = 0.0;
        let view = t.view.take();
        if let (Some(v), Some(c)) = (view, &self.chrome) {
            c.content.remove_child_view(Some(&mut v.view()));
        }
        self.refresh_tab(id);
    }

    /// Sleep background tabs idle for `idle`. With `probe`, each tab is
    /// first asked whether it is safe (nothing playing, no unsent form
    /// input) and sleeps only if it answers; without, sleep right away
    /// (the explicit "Sleep Other Tabs" command).
    pub(super) fn sleep_idle_tabs(&mut self, idle: std::time::Duration, probe: bool) {
        let ids: Vec<u32> = self
            .tabs
            .iter()
            .filter(|t| Some(t.id) != self.active && t.view.is_some() && !t.loading && t.devtools.is_none())
            .filter(|t| t.last_active.elapsed() >= idle)
            .map(|t| t.id)
            .collect();
        for id in ids {
            if !probe {
                self.sleep_tab(id);
            } else if let Some(f) = self.tab(id).and_then(|t| t.browser.as_ref()).and_then(|b| b.main_frame()) {
                f.execute_java_script(Some(&cs(IDLE_PROBE_JS)), None, 0);
            }
        }
    }
}

/// Logs the idle mark unless the page is playing media or holds edited,
/// unsubmitted form fields.
const IDLE_PROBE_JS: &str = r#"(() => {
  try {
    const playing = [...document.querySelectorAll('video,audio')].some(e => !e.paused && !e.ended)
      || (navigator.mediaSession && navigator.mediaSession.playbackState === 'playing');
    const editing = [...document.querySelectorAll('textarea,input:not([type=hidden]):not([type=checkbox]):not([type=radio]):not([type=submit]):not([type=button])')]
      .some(e => e.value !== e.defaultValue)
      || [...document.querySelectorAll('[contenteditable=""],[contenteditable="true"]')].some(e => e.textContent.trim().length > 0);
    if (!playing && !editing) console.log('__dim_idle__');
  } catch (e) {}
})();"#;

/// Paint a tab's surfaces in `bg` (the × chip keeps its own color).
fn tab_set_bg(t: &Tab, bg: u32, indicator: bool, chip: Option<u32>) {
    for p in [&t.panel, &t.body, &t.row, &t.slot] {
        p.set_background_color(bg);
    }
    t.indicator.set_background_color(if indicator { ACCENT } else { bg });
    for b in [&t.title_btn, &t.icon_btn] {
        b.set_background_color(bg);
    }
    t.close_btn.set_background_color(chip.unwrap_or(bg));
}

/// Site icons persist as small PNGs in `<data>/icons/`, named by a hash of
/// the origin, so restored tabs show their icon before the page loads.
fn icon_path(dir: &std::path::Path, origin: &str) -> std::path::PathBuf {
    // FNV-1a: stable across runs (unlike std's randomized hasher).
    let hash = origin.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    dir.join("icons").join(format!("{hash:016x}.png"))
}

fn save_icon(dir: &std::path::Path, origin: &str, icon: &Image) {
    let (mut w, mut h) = (0, 0);
    let Some(png) = icon.as_png(2.0, 1, Some(&mut w), Some(&mut h)) else { return };
    let mut bytes = vec![0u8; png.size()];
    png.data(Some(&mut bytes), 0);
    let path = icon_path(dir, origin);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, bytes);
}

fn load_icon(dir: &std::path::Path, origin: &str) -> Option<Image> {
    if origin.is_empty() {
        return None;
    }
    let bytes = std::fs::read(icon_path(dir, origin)).ok()?;
    let icon = image_create()?;
    (icon.add_png(2.0, Some(&bytes)) != 0).then_some(icon)
}

/// A 16pt icon (crisp on retina when the source is 32px).
fn normalize_icon(image: &Image) -> Image {
    if image.width() > 16 {
        let (mut pw, mut ph) = (0, 0);
        if let Some(png) = image.as_png(1.0, 1, Some(&mut pw), Some(&mut ph)) {
            let mut bytes = vec![0u8; png.size()];
            png.data(Some(&mut bytes), 0);
            if let Some(scaled) = image_create() {
                if scaled.add_png(pw as f32 / 16.0, Some(&bytes)) != 0 {
                    return scaled;
                }
            }
        }
    }
    image.clone()
}

/// ⌘1–⌘8 select tabs 1–8, ⌘9 the last one.
pub(super) fn tab_hint(index: usize, count: usize) -> String {
    match index {
        i if i < 8 => format!("⌘{}", i + 1),
        i if i + 1 == count => "⌘9".to_string(),
        _ => String::new(),
    }
}
