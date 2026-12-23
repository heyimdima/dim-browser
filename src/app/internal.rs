//! Dim's own pages: the start page, the welcome tour and history.

use super::*;

impl App {
    /// The new-tab page: a search box and the sites visited most.
    pub(super) fn show_start_page(&mut self) {
        self.show_start_page_in(self.w.active);
    }

    pub(super) fn show_start_page_in(&mut self, i: usize) {
        let sites = self.top_sites(8);
        let html = pages::start(&sites, self.w.private);
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.internal = Some("start");
        tab.failed = None;
        tab.url.clear();
        self.show_own(i, &html);
    }

    /// The sites visited most, one per host: (name, address).
    pub(super) fn top_sites(&self, max: usize) -> Vec<(String, String)> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut hosts: HashMap<String, (f64, String)> = HashMap::new();
        for v in self.history.entries() {
            let Some((scheme, _)) = v.url.split_once("://") else { continue };
            // Host with its port, so a local server keeps working.
            let host = v.url[scheme.len() + 3..].split(['/', '?', '#']).next().unwrap_or("").to_string();
            if host.is_empty() || host.contains('@') || !(scheme == "https" || scheme == "http") {
                continue;
            }
            let e = hosts.entry(host.clone()).or_insert((0.0, format!("{scheme}://{host}/")));
            e.0 += v.rank(now);
        }
        let mut ranked: Vec<(String, (f64, String))> = hosts.into_iter().collect();
        ranked.sort_by(|a, b| b.1 .0.partial_cmp(&a.1 .0).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        ranked.into_iter().take(max).map(|(host, (_, url))| (host.trim_start_matches("www.").to_string(), url)).collect()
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

    /// The tour's page is clear, for the ink behind it; every other page
    /// has Dim's dark background.
    pub(super) fn sync_clear(&mut self) {
        let Some(tab) = self.w.tabs.get_mut(self.w.active) else { return };
        let clear = tab.internal == Some("welcome");
        if let Some(web) = tab.web.as_ref().filter(|_| tab.clear != clear) {
            tab.clear = clear;
            let solid = NSNumber::new_bool(!clear);
            let _: () = unsafe { msg_send![&**web, setValue: &*solid, forKey: ns_string!("drawsBackground")] };
        }
        if self.w.clear != clear {
            self.w.clear = clear;
            self.ink_layout();
            set_bg(&self.w.content, &rgb(BG, if clear { 0.0 } else { 1.0 }));
            set_border(&self.w.content, &white(if clear { 0.0 } else { 0.08 }), 1.0);
        }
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
                    self.tour_ink(0);
                }
            }
            (Some("welcome"), l) if l.starts_with("dim://welcome-ink?") && self.w.active == i => {
                match l["dim://welcome-ink?".len()..].parse::<usize>() {
                    Ok(mood) => self.tour_ink(mood),
                    Err(_) => self.remove_ink(self.w.space),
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
