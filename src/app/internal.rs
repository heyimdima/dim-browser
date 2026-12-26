//! Dim's own pages: the start page, the welcome tour and history.

use super::*;

impl App {
    /// The new-tab page: a search box and the sites visited most.
    pub(super) fn show_start_page(&mut self) {
        self.show_start_page_in(self.w.active);
    }

    pub(super) fn show_start_page_in(&mut self, i: usize) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let sites: Vec<_> = store::top_sites(self.history.entries(), now, 8).into_iter().map(|s| (s.clone(), self.site_icon(&s))).collect();
        let Some(tone) = self.w.tabs.get(i).map(|t| self.tone_of(t.space)) else { return };
        let html = pages::start(&sites, self.w.private, tone);
        let tab = &mut self.w.tabs[i];
        tab.internal = Some("start");
        tab.told = tone;
        tab.failed = None;
        tab.url.clear();
        self.show_own(i, &html);
        self.sync_clear();
    }

    /// What is behind a clear page in space `i`: dark ink (night), bright ink
    /// (day) or, if the user asked macOS for less, none (plain).
    fn tone_of(&self, i: usize) -> &'static str {
        match (ink_ui::plain(), self.bright_ink(i)) {
            (true, _) => "plain",
            (_, true) => "day",
            (_, false) => "night",
        }
    }

    /// The first-run tour, in tab `i`. `fresh` is the very first launch.
    pub(super) fn show_welcome(&mut self, i: usize, fresh: bool) {
        // The tour's first click pours ink.
        crate::ink::warm(std::time::Duration::ZERO);
        let state = pages::Welcome {
            fresh: fresh && self.w.spaces[self.w.space].ink.is_none(),
            vertical: self.config.vertical_tabs,
            open: self.config.sidebar_visible,
            block: self.config.block_trackers,
            engine: settings::ENGINES.iter().position(|e| e.1 == self.config.search_url).map_or(-1, |i| i as i32),
            engines: settings::ENGINES.iter().map(|e| e.0).collect(),
            inks: ink_ui::MOODS.iter().map(|(name, back, dyes)| {
                let mut colors: Vec<String> = dyes[..3].iter().map(|d| format!("#{:06x}", crate::ink::DYES[*d])).collect();
                colors.push(format!("#{back:06x}"));
                (*name, colors)
            }).collect(),
            ink: if self.w.spaces[self.w.space].ink.is_some() { -2 } else if fresh { 0 } else { -1 },
            tone: self.tone_name(),
            is_default: settings::is_default_browser(),
        };
        let html = pages::welcome(&state);
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.internal = Some("welcome");
        tab.failed = None;
        tab.url.clear();
        tab.title = "Welcome to Dim".to_string();
        self.show_own(i, &html);
        self.refresh();
    }

    /// The start page and the tour are clear, for the ink behind them; every
    /// other page has a background. A start page also hears what that ink is
    /// like when it changes, seen or not.
    pub(super) fn sync_clear(&mut self) {
        for i in 0..self.w.tabs.len() {
            let tone = self.tone_of(self.w.tabs[i].space);
            let tab = &mut self.w.tabs[i];
            let Some(web) = &tab.web else { continue };
            let clear = matches!(tab.internal, Some("welcome" | "start"));
            if std::mem::replace(&mut tab.clear, clear) != clear
                // (Not public: without it these have a plain background.)
                && web.respondsToSelector(sel!(_setDrawsBackground:)) {
                    let _: () = unsafe { msg_send![&**web, _setDrawsBackground: !clear] };
                }
            if tab.internal == Some("start") && std::mem::replace(&mut tab.told, tone) != tone {
                unsafe { web.evaluateJavaScript_completionHandler(&ns(&format!("tone('{tone}')")), None) };
            }
        }
        let shown = self.on_screen();
        let clear = [0, 1].map(|k| shown.get(k).is_some_and(|&i| self.w.tabs.get(i).is_some_and(|t| t.clear)));
        // One of Dim's own is here at once: the ink is the most of it.
        if clear[0] && let Some(a) = self.w.awaited.take_if(|a| !a.late) {
            self.reveal(&a);
        }
        let awaited = self.w.awaited.is_some();
        // What fades in over bare ink does so while that stays as it is.
        let covers = self.w.clear.iter().zip(clear).any(|(was, is)| *was && !is);
        if covers && !awaited && self.w.fades.is_none() && self.motion() && self.w.window.isVisible() {
            self.start_fade();
        }
        let fading = awaited || self.w.fades.is_some_and(|t| Instant::now() < t);
        if !fading {
            self.w.fades = None;
        }
        // (In every card: two may be where one was.)
        let bare = fading && self.w.clear.contains(&true);
        let clear = [0, 1].map(|k| clear[k] || bare && k < shown.len());
        if self.w.clear != clear {
            // A page of Dim's that has only now turned out to be clear: the
            // one it came over is under it, and would show to the end.
            if let Some(old) = self.w.under.as_ref().filter(|_| clear[0] && !self.w.clear[0] && !awaited) {
                Self::fade_out(old);
            }
            self.w.clear = clear;
            self.ink_layout();
            self.paint_cards();
        }
    }

    /// A start page has loaded. Its ink may have changed on the way, when it
    /// could not hear of it yet.
    pub(super) fn start_page_loaded(&mut self, i: usize) {
        if self.w.tabs[i].internal == Some("start") {
            self.w.tabs[i].told = "";
            self.sync_clear();
        }
    }

    /// Does the window's ink show through this card?
    pub(super) fn is_clear(&self, card: &NSView) -> bool {
        self.cards().into_iter().zip(self.w.clear).any(|(c, clear)| clear && std::ptr::eq(c, card))
    }

    /// Tell a tour on screen whether the ink behind it is dark or bright.
    pub(super) fn tell_tour(&self) {
        self.tour_js(&format!("tone('{}')", self.tone_name()));
    }

    pub(super) fn tour_js(&self, js: &str) {
        if let Some(web) = self.w.tabs.get(self.w.active).filter(|t| t.internal == Some("welcome")).and_then(|t| t.web.as_ref()) {
            unsafe { web.evaluateJavaScript_completionHandler(&ns(js), None) };
        }
    }

    /// The default browser may have changed: macOS asks first, so this looks
    /// again once Dim is back in front.
    pub(super) fn sync_default(&self) {
        self.tour_js(&format!("isDefault({})", settings::is_default_browser()));
        if let Some(ui) = &self.settings {
            ui.sync_default();
        }
    }

    /// A `dim://` link was followed on one of Dim's own pages, `page` being
    /// that page's address. What it may do depends on the page.
    pub(super) fn own_link(&mut self, web: usize, page: &str, link: &str, clicked: bool) {
        let Some(i) = self.index_of_web(web).filter(|&i| self.w.tabs[i].is_own(page)) else { return };
        if self.w.tabs[i].failed.is_some() {
            // Only ever clicked: no script runs on an error page.
            match link.strip_prefix("dim://cert-proceed?") {
                Some(word) if clicked => self.cert_proceed(i, word),
                None if clicked && link == "dim://reload" => self.reload_tab(i, false),
                _ => {}
            }
            return;
        }
        match (self.w.tabs[i].internal, link) {
            (Some("history"), l) if l.starts_with("dim://history-forget?u=") => {
                self.history.remove(&pages::percent_decode(&l["dim://history-forget?u=".len()..]));
                self.show_history(i);
            }
            (Some("history"), "dim://history-clear") => {
                if self.confirm("Clear all browsing history?", "This cannot be undone.", "Clear History") {
                    self.history.clear();
                    self.forget_site_icons();
                    self.forget_closed();
                    self.show_history(i);
                }
            }
            (Some("start"), l) if l.starts_with("dim://go?q=") => {
                let typed = pages::percent_decode(&l["dim://go?q=".len()..]);
                let url = omnibox::classify(&typed).to_url();
                self.load(i, &url);
                self.refresh();
            }
            (Some("welcome"), "dim://welcome-set?tabs=top") | (Some("welcome"), "dim://welcome-set?tabs=sidebar") => {
                self.config.vertical_tabs = link.ends_with("sidebar");
                self.config.sidebar_visible = true;
                self.config_changed();
            }
            (Some("welcome"), "dim://welcome-set?sidebar=open") | (Some("welcome"), "dim://welcome-set?sidebar=hidden") => {
                self.config.sidebar_visible = link.ends_with("open");
                self.config_changed();
            }
            (Some("welcome"), "dim://welcome-set?block=on") | (Some("welcome"), "dim://welcome-set?block=off") => {
                self.set_blocking(link.ends_with("on"));
                self.config_changed();
            }
            (Some("welcome"), "dim://welcome-default") => self.handle(Event::MakeDefault),
            (Some("welcome"), "dim://welcome-hello") => {
                if self.w.active == i && self.w.spaces[self.w.space].ink.is_none() && self.ink.is_none() {
                    self.pour_mood(0);
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-ink?") && self.w.active == i => {
                if let Ok(mood) = l["dim://welcome-ink?".len()..].parse::<usize>() {
                    self.pour_mood(mood);
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-drop?") && self.w.active == i => {
                let at: Vec<f64> = l["dim://welcome-drop?".len()..].split(',').filter_map(|n| n.parse().ok()).collect();
                if let [x, y] = at[..] {
                    let page = self.w.content.frame().origin;
                    self.tour_drop(page.x + x, page.y + y);
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-set?search=") => {
                let engine = l["dim://welcome-set?search=".len()..].parse::<usize>().ok().and_then(|k| settings::ENGINES.get(k));
                if let Some(engine) = engine {
                    self.config.search_url = engine.1.to_string();
                    omnibox::set_search_url(engine.1);
                    self.config_changed();
                }
            }
            (Some("welcome"), "dim://welcome-done") | (Some("welcome"), "dim://welcome-done?plain")
                if self.w.active == i => {
                    if link.ends_with("plain") {
                        self.remove_ink(self.w.space);
                    }
                    self.w.tabs[i].title = "New Tab".to_string();
                    self.show_start_page();
                    self.refresh();
                }
            _ => {}
        }
    }

    /// Show the history page in tab `i`.
    pub(super) fn show_history(&mut self, i: usize) {
        let html = pages::history(self.history.entries());
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.internal = Some("history");
        tab.failed = None;
        tab.url = "dim://history".to_string();
        tab.title = "History".to_string();
        self.show_own(i, &html);
        self.refresh();
    }
}
