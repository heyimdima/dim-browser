//! Tabs: opening, loading, sleeping, closing and moving them.

use super::*;

/// "host" of a URL, without port (or, for IPv6, brackets).
pub(super) fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|p| p.1).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map(|p| p.1).unwrap_or(authority);
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next(),
        None => host.split(':').next(),
    };
    host.unwrap_or("").to_ascii_lowercase()
}

/// The private window a page is in, if it is in one. `None` while a handler
/// is running: then it cannot be told.
pub fn private_window(web: usize) -> Option<Option<isize>> {
    with_app(|app| {
        let found = app.locate(|t| t.holds(web));
        (found && app.w.private).then_some(app.w.id)
    })
}

/// Show the tab with this page, so what it asks is seen to come from it.
pub fn bring_to_front(web: usize) {
    with_app(|app| {
        app.locate(|t| t.holds(web));
        if let Some(i) = app.index_of_web(web).filter(|&i| i != app.w.active) {
            app.activate(i);
            app.layout();
        }
    });
}

/// A page opened by `window.open` / target=_blank must use WebKit's config.
pub fn popup_tab(opener: usize, config: &WKWebViewConfiguration) -> Option<Retained<WKWebView>> {
    with_app(|app| {
        // The new tab belongs to the window of the page that opened it.
        app.locate(|t| t.holds(opener));
        let i = app.insert_tab(Some(config));
        app.w.tabs[i].nav.popup = true;
        app.w.tabs[i].nav.by_page = true;
        app.activate(i);
        app.layout();
        app.w.tabs[i].web.clone()
    })
    .flatten()
}

/// `tabs.create()` from an extension. `None` while a handler is running.
pub fn extension_tab(url: Option<String>, active: bool, config: Option<Retained<WKWebViewConfiguration>>) -> Option<Retained<objc2::runtime::ProtocolObject<dyn WKWebExtensionTab>>> {
    with_app(|app| {
        let i = app.insert_tab(config.as_deref());
        if let Some(url) = url.as_ref().filter(|u| !u.starts_with("dim:")) {
            app.load(i, url);
        }
        if active {
            app.activate(i);
        }
        app.layout();
        ExtTab::proto(&app.w.tabs[i].ext)
    })
}

/// What Dim follows of a web view, told as `Event::Web`.
const WATCHED: [&str; 4] = ["title", "URL", "estimatedProgress", "loading"];

/// The same with what only some versions of WebKit tell (it is not public):
/// whether the page can be heard.
fn watched(web: &WKWebView) -> impl Iterator<Item = &'static str> {
    WATCHED.into_iter().chain(web.respondsToSelector(sel!(_isPlayingAudio)).then_some("_isPlayingAudio"))
}

/// Keep a page quiet, or let it be heard again. (Not public.)
fn hush(web: &WKWebView, muted: bool) {
    if web.respondsToSelector(sel!(_setPageMuted:)) {
        // (`_WKMediaMutedState`: 1 is its sound, not its microphone.)
        let _: () = unsafe { msg_send![web, _setPageMuted: isize::from(muted)] };
    }
}

/// Have WebKit say when a page is first worth seeing (`Event::Drawn`). (Not
/// public.)
fn tell_when_drawn(web: &WKWebView) {
    if web.respondsToSelector(sel!(_setObservedRenderingProgressEvents:)) {
        let _: () = unsafe { msg_send![web, _setObservedRenderingProgressEvents: crate::handler::WORTH_SEEING] };
    }
}

/// Have a page be light or dark, if it can be both: this is what it hears as
/// `prefers-color-scheme`. macOS's own setting would only reach it through the
/// window, which is always dark.
fn ask_for(web: &WKWebView, light: bool) {
    let name = unsafe { if light { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
    web.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    // Until its first page is drawn it is Dim's color too, not WebKit's
    // lighter grey, which flashes. (Not public.)
    if web.respondsToSelector(sel!(_setBackgroundColor:)) {
        let _: () = unsafe { msg_send![web, _setBackgroundColor: &*page_color(light)] };
    }
}

/// What is there before a page is drawn.
fn page_color(light: bool) -> Retained<NSColor> {
    rgb(if light { BG_LIGHT } else { BG }, 1.0)
}

impl Tab {
    /// Is this its web view?
    pub(super) fn holds(&self, web: usize) -> bool {
        self.web.as_ref().is_some_and(|w| Retained::as_ptr(w) as usize == web)
    }

    /// What is heard of it. A sleeping tab says nothing.
    pub(super) fn sound(&self) -> Sound {
        match (self.web.is_some(), self.muted, self.playing) {
            (true, true, _) => Sound::Muted,
            (true, false, true) => Sound::On,
            _ => Sound::None,
        }
    }

    /// Let go of the page and all that WebKit keeps for it. It may still be
    /// seen (`under` another) for a moment.
    pub(super) fn drop_web(&mut self, handler: &Handler, under: bool) {
        self.ext.set_web(None);
        self.clear = false;
        self.drawn = false;
        self.playing = false;
        let Some(web) = self.web.take() else { return };
        crate::dialogs::forget(Retained::as_ptr(&web) as usize);
        unsafe {
            for key in watched(&web) {
                web.removeObserver_forKeyPath(handler, &ns(key));
            }
            crate::handler::let_go(&web);
            web.setUIDelegate(None);
            web.stopLoading();
        }
        if under {
            hush(&web, true);
        } else {
            web.removeFromSuperview();
        }
    }
}

impl App {
    /// The page on screen.
    pub(super) fn page(&self) -> Option<&Retained<WKWebView>> {
        self.w.tabs.get(self.w.active)?.web.as_ref()
    }

    /// The web view of tab `i`, made now if it was asleep.
    pub(super) fn wake(&mut self, i: usize) -> Retained<WKWebView> {
        if let Some(web) = &self.w.tabs[i].web {
            return web.clone();
        }
        let light = self.light_pages(self.w.tabs[i].space);
        let web = self.make_web(self.w.tabs[i].id, &self.configuration(), light);
        let tab = &mut self.w.tabs[i];
        tab.light = light;
        if tab.zoom != 1.0 {
            unsafe { web.setPageZoom(tab.zoom) };
        }
        if tab.muted {
            hush(&web, true);
        }
        tab.ext.set_web(Some(&web));
        tab.web = Some(web.clone());
        web
    }

    /// Whether pages in space `i` are asked to be light: as was chosen for it,
    /// or as bright as its ink. macOS's own setting has no say.
    pub(super) fn light_pages(&self, i: usize) -> bool {
        self.w.spaces.get(i).is_some_and(|s| s.light.unwrap_or_else(|| self.bright_ink(i)))
    }

    /// Have every page be as light or dark as its space says, also those not
    /// on screen, so that none changes while one looks at it. Part of every
    /// layout.
    pub(super) fn sync_pages(&mut self) {
        let light: Vec<bool> = (0..self.w.spaces.len()).map(|i| self.light_pages(i)).collect();
        let of = |i: usize| light.get(i).copied().unwrap_or(false);
        for tab in &mut self.w.tabs {
            let want = of(tab.space);
            if std::mem::replace(&mut tab.light, want) != want
                && let Some(web) = &tab.web {
                    ask_for(web, want);
                }
        }
        let here = of(self.w.space);
        if std::mem::replace(&mut self.w.light, here) != here {
            self.paint_cards();
        }
    }

    /// Color what is behind the pages, and the line around them.
    pub(super) fn paint_cards(&self) {
        for (card, clear) in self.cards().into_iter().zip(self.w.clear) {
            // (What a page left there while it got its size.)
            if clear && let Some(layer) = card.layer() {
                layer.removeAnimationForKey(ns_string!("dim-fill"));
            }
            set_bg(card, &page_color(self.w.light).colorWithAlphaComponent(if clear { 0.0 } else { 1.0 }));
            let line = if self.w.light { rgb(0, 0.1) } else { white(0.08) };
            set_border(card, &line.colorWithAlphaComponent(if clear { 0.0 } else { line.alphaComponent() }), 1.0);
        }
    }

    pub(super) fn configuration(&self) -> Retained<WKWebViewConfiguration> {
        let config = unsafe { WKWebViewConfiguration::new(self.mtm) };
        unsafe {
            config.setApplicationNameForUserAgent(Some(&ns(&self.user_agent_suffix)));
            config.setWebsiteDataStore(&self.site_store());
            config.setWebExtensionController(Some(&self.ext_controller));
            let controller = config.userContentController();
            for list in self.active_rules() {
                controller.addContentRuleList(&list);
            }
            glide::listen(&controller, self.mtm);
            let prefs = config.preferences();
            prefs.setElementFullscreenEnabled(true);
            // Web Inspector (right-click → Inspect Element, or ⌥⌘I). (Not public.)
            if prefs.respondsToSelector(sel!(_setDeveloperExtrasEnabled:)) {
                let _: () = msg_send![&*prefs, _setDeveloperExtrasEnabled: true];
            }
            full_frame_rate(&prefs);
            // One pool for all tabs. Each would otherwise get its own, and
            // could not use the process WebKit warms up for the next page.
            thread_local! {
                static POOL: std::cell::OnceCell<Retained<AnyObject>> = const { std::cell::OnceCell::new() };
            }
            POOL.with(|pool| {
                let pool = pool.get_or_init(|| msg_send![&*config, processPool]);
                let _: () = msg_send![&*config, setProcessPool: &**pool];
            });
        }
        config
    }

    /// A web view for the tab `id`, asking pages to be light or dark.
    fn make_web(&self, id: u32, config: &WKWebViewConfiguration, light: bool) -> Retained<WKWebView> {
        let mtm = self.mtm;
        let web = unsafe { WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), self.w.content.bounds(), config) };
        unsafe {
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*self.handler)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(&*self.handler)));
            web.setAllowsBackForwardNavigationGestures(true);
            web.setAllowsMagnification(true);
            web.setInspectable(true);
            if self.test && web.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
                let _: () = msg_send![&*web, _setWindowOcclusionDetectionEnabled: false];
            }
            for key in watched(&web) {
                web.addObserver_forKeyPath_options_context(&self.handler, &ns(key), NSKeyValueObservingOptions::New, id as usize as *mut c_void);
            }
        }
        tell_when_drawn(&web);
        ask_for(&web, light);
        web.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        web
    }

    /// Create a tab at the end (not yet active). Returns its index.
    pub(super) fn insert_tab(&mut self, config: Option<&WKWebViewConfiguration>) -> usize {
        let light = self.light_pages(self.w.space);
        let web = match config {
            Some(c) => self.make_web(self.next_id, c, light),
            None => self.make_web(self.next_id, &self.configuration(), light),
        };
        self.insert(Some(web))
    }

    /// Create a tab, asleep if it is given no web view.
    fn insert(&mut self, web: Option<Retained<WKWebView>>) -> usize {
        let mtm = self.mtm;
        let id = self.next_id;
        self.next_id += 1;
        let pill = DimView::new(mtm, Role::Tab, id);
        set_radius(&pill, 7.0);
        let icon = NSImageView::new(mtm);
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        icon.setImage(self.globe.as_deref());
        icon.setContentTintColor(Some(&self.tone(FAINT)));
        let title = label(mtm, "New Tab", &font(12.0, false, false), &self.tone(MUTED));
        let hint = label(mtm, "", &font(10.5, false, true), &self.tone(FAINT));
        hint.setAlignment(NSTextAlignment::Center);
        let close = DimView::new(mtm, Role::TabClose, id);
        set_radius(&close, 5.0);
        let close_icon = symbol(mtm, "xmark", 8.5, &self.tone(MUTED));
        close_icon.setFrame(rect(0.0, 0.0, 18.0, 18.0));
        close.addSubview(&close_icon);
        close.setHidden(true);
        let sound = DimView::new(mtm, Role::TabSound, id);
        set_radius(&sound, 5.0);
        let sound_icon = symbol(mtm, "speaker.wave.2.fill", 9.0, &self.tone(MUTED));
        sound_icon.setFrame(rect(0.0, 0.0, 20.0, 18.0));
        sound.addSubview(&sound_icon);
        sound.setHidden(true);
        pill.addSubview(&sound);
        pill.addSubview(&icon);
        pill.addSubview(&title);
        pill.addSubview(&hint);
        pill.addSubview(&close);
        let marks = Marks::new(&pill);
        if self.config.vertical_tabs {
            self.w.strip.addSubview(&pill);
        } else {
            self.w.tabbar.addSubview(&pill);
        }

        let ext_tab = ExtTab::new(mtm, id, web.as_ref());
        self.w.tabs.push(Tab {
            id,
            ext: ext_tab.clone(),
            web,
            title: String::new(),
            url: String::new(),
            loading: false,
            progress: 0.0,
            started: None,
            load_ms: None,
            icon_url: String::new(),
            pending: None,
            failed: None,
            internal: None,
            nav: Nav::default(),
            clear: false,
            drawn: false,
            told: "",
            light: self.light_pages(self.w.space),
            zoom: 1.0,
            playing: false,
            muted: false,
            blocked: 0,
            space: self.w.space,
            folder: None,
            home: None,
            home_title: None,
            view: TabView { pill, icon, title, hint, close, close_icon, sound, sound_icon, marks, look: RefCell::new(None) },
        });
        self.sync_ext();
        unsafe { self.ext_controller.didOpenTab(&ExtTab::proto(&ext_tab)) };
        self.w.tabs.len() - 1
    }

    /// Open a tab. `restored` tabs keep their URL unloaded until shown.
    pub(super) fn add_tab(&mut self, url: Option<&str>, restored: Option<(String, String)>, background: bool) -> usize {
        if let Some((url, title)) = restored {
            let url = omnibox::without_login(url);
            // Stays asleep until the user (or session restore) shows it.
            let i = self.insert(None);
            let tab = &mut self.w.tabs[i];
            tab.ext.sleeps_at(&url, &title);
            tab.title = title;
            tab.url = url.clone();
            tab.pending = Some(url);
            return i;
        }
        let i = self.insert_tab(None);
        if let Some(url) = url {
            self.load(i, url);
        }
        if !background || self.w.tabs.len() == 1 {
            self.activate(i);
        }
        i
    }

    pub(super) fn load(&mut self, i: usize, url: &str) {
        if url == "dim://history" {
            return self.show_history(i);
        }
        if url.starts_with("dim:") {
            return; // Those are links on Dim's own pages, not places.
        }
        if self.w.tabs.get(i).and_then(|t| t.web.as_ref()).map(|web| leaves_extension(web, url)).unwrap_or(false) {
            self.add_tab(Some(url), None, false);
            return self.layout();
        }
        self.go_to(i, url);
    }

    /// A link on a page, opened in a new tab: in the page's own window, and
    /// signed in to the same sites.
    pub(super) fn open_from(&mut self, web: usize, url: &str, background: bool) {
        let from = self.index_of_web(web).filter(|_| self.w.private);
        let config = self.configuration();
        if let Some(web) = from.and_then(|i| self.w.tabs[i].web.as_ref()) {
            unsafe { config.setWebsiteDataStore(&web.configuration().websiteDataStore()) };
        }
        let i = self.insert_tab(Some(&config));
        self.w.tabs[i].nav.by_page = true;
        self.load(i, url);
        if !background {
            self.activate(i);
        }
        self.layout();
    }

    pub(super) fn activate(&mut self, i: usize) {
        motion::together(|| self.activate_now(i));
    }

    fn activate_now(&mut self, i: usize) {
        if i >= self.w.tabs.len() {
            return;
        }
        let previous = self.w.tabs.get(self.w.active).filter(|_| self.w.active != i).map(|t| ExtTab::proto(&t.ext));
        if let Some(old) = self.w.tabs.get(self.w.active).filter(|_| self.w.active != i) {
            self.w.before = Some(old.id);
        }
        let from = self.w.active;
        let mut crosses = false;
        if from < self.w.tabs.len() && from != i && self.w.tabs[from].space == self.w.tabs[i].space {
            // One page for two, or two for one: the cards are not the same.
            crosses = self.mate(i) != Some(from) && (self.mate(i).is_some() || self.mate(from).is_some()) && !self.w.dragging && !self.in_motion;
            if self.never_seen() {
                crosses = false;
            } else if crosses {
                self.leave_pages();
            } else {
                self.keep_under();
            }
        }
        self.w.active = i;
        self.w.space = self.w.tabs[i].space;
        self.w.space_last.insert(self.w.space, self.w.tabs[i].id);
        self.sync_ext();
        unsafe { self.ext_controller.didActivateTab_previousActiveTab(&ExtTab::proto(&self.w.tabs[i].ext), previous.as_deref()) };
        // (Nothing has to move or fade for those that never left the screen.)
        let instead = std::mem::take(&mut self.w.unseen);
        let crosses = crosses || instead && !self.comes_back();
        self.w.way_back = self.way_back();
        let other_cards = self.show_pages() || instead;
        if let Some(web) = self.page().filter(|_| !self.w.palette.open) {
            self.w.window.makeFirstResponder(Some(web));
        }
        if other_cards {
            self.layout();
            if crosses {
                self.bring_pages(0.0);
            }
        } else if from != i && self.mate(i) == Some(from) && self.config.vertical_tabs {
            // The active one of two has more of their row.
            self.animated(|a| a.layout());
        } else {
            self.refresh();
        }
    }

    /// Close a tab. One kept in a folder goes to sleep first and stays;
    /// closing it again while it sleeps (or when it has no page to come back
    /// to) takes it out for good.
    pub(super) fn close_tab(&mut self, i: usize) {
        if let Some(id) = self.w.tabs.get(i).map(|t| t.id)
            && !self.ask_first(Leaving::Tab(id)) {
                self.close_tab_now(i);
            }
    }

    pub(super) fn close_tab_now(&mut self, i: usize) {
        let sleeps = |t: &Tab| t.folder.is_some() && t.pending.is_none() && !t.url.is_empty() && t.internal.is_none();
        if self.w.tabs.get(i).map(sleeps).unwrap_or(false) {
            self.sleep_tab(i);
        } else {
            self.remove_tab(i);
        }
    }

    /// What was to come up in a tab went elsewhere: to a download, or another
    /// app. If there is nothing else in it, and a page opened it, it goes
    /// again, and one is back where one was.
    pub(super) fn left_empty(&mut self, ptr: usize) {
        let Some(i) = self.index_of_web(ptr).filter(|&i| self.w.tabs[i].is_empty()) else { return };
        let Some(web) = &self.w.tabs[i].web else { return };
        let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
            if unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSNumber>()).is_none_or(|n| n.boolValue()) {
                dispatch(Event::Emptied(ptr));
            }
        });
        unsafe { web.evaluateJavaScript_completionHandler(&ns("!document.body||!document.body.hasChildNodes()"), Some(&block)) };
    }

    /// And nothing is written there.
    pub(super) fn emptied(&mut self, ptr: usize) {
        let Some(i) = self.index_of_web(ptr).filter(|&i| self.w.tabs[i].is_empty()) else { return };
        let shown = i == self.w.active;
        if self.w.tabs[i].nav.by_page && self.w.tabs.len() > 1 {
            let space = self.w.tabs[i].space;
            let before = self.w.before.and_then(|id| self.index_of(id)).filter(|&b| b != i && self.w.tabs[b].space == space);
            if let Some(b) = before.filter(|_| shown) {
                self.activate(b);
            }
            return self.remove_tab(i);
        }
        self.w.tabs[i].url.clear();
        if shown {
            // (WebKit drew something white there on the way.)
            self.await_page(true);
            self.show_start_page();
        }
        self.refresh();
    }

    /// Mute a tab, or let it be heard again.
    pub(super) fn toggle_mute(&mut self, i: usize) {
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        tab.muted = !tab.muted;
        if let Some(web) = &tab.web {
            hush(web, tab.muted);
        }
        self.paint_tabs();
    }

    /// Put a tab to sleep: its page is dropped and it reloads its address
    /// (a folder tab: the address it was kept at) when next shown.
    pub(super) fn unload(&mut self, i: usize) {
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        if tab.pending.is_some() || tab.url.is_empty() || tab.internal.is_some() {
            return;
        }
        let home = tab.home.clone().unwrap_or_else(|| tab.url.clone());
        tab.pending = Some(home.clone());
        tab.url = home;
        if let Some(title) = &tab.home_title {
            tab.title = title.clone();
        }
        tab.loading = false;
        tab.progress = 0.0;
        tab.blocked = 0;
        tab.reset_nav();
        tab.drop_web(&self.handler, false);
        tab.ext.sleeps_at(&tab.url, &tab.title);
    }

    pub(super) fn sleep_tab(&mut self, i: usize) {
        let mate = self.mate(i);
        if let Some(id) = self.w.tabs.get(i).map(|t| t.id) {
            self.w.splits.retain(|s| s.left != id && s.right != id);
        }
        self.unload(i);
        if i == self.w.active {
            let space = self.w.tabs[i].space;
            let awake = |t: &Tab| t.space == space && t.pending.is_none();
            let next = mate.or_else(|| (i + 1..self.w.tabs.len()).chain(0..i).find(|&t| awake(&self.w.tabs[t])));
            match next {
                Some(t) => self.activate(t),
                None => {
                    let t = self.insert_tab(None);
                    self.activate(t);
                    self.show_start_page();
                }
            }
        }
        self.layout();
        self.save_session();
    }

    pub(super) fn remove_tab(&mut self, i: usize) {
        if i >= self.w.tabs.len() {
            return;
        }
        let mate = self.mate(i).map(|m| self.w.tabs[m].id);
        if i == self.w.active {
            self.keep_under();
        }
        let mut tab = self.w.tabs.remove(i);
        if !tab.url.is_empty() && !tab.url.starts_with("about:") {
            self.note_closed(tab.url.clone());
        }
        let under = tab.web.clone().filter(|w| self.w.under.as_ref() == Some(w) || self.w.deep.contains(w));
        tab.drop_web(&self.handler, under.is_some());
        tab.view.pill.removeFromSuperview();
        self.sync_ext();
        unsafe { self.ext_controller.didCloseTab_windowIsClosing(&ExtTab::proto(&tab.ext), self.w.tabs.is_empty()) };
        if self.w.hover_tab == Some(tab.id) {
            self.w.hover_tab = None;
        }
        self.after_tab_left(i, tab.space, mate);
    }

    /// The tab that was at index `i` (in `space`) has gone, closed or moved
    /// away: pick what to show now, or close the window if it was the last.
    /// `mate` was beside it in a split.
    pub(super) fn after_tab_left(&mut self, i: usize, space: usize, mate: Option<u32>) {
        if self.w.tabs.is_empty() {
            if self.others.is_empty() && self.running_count() > 0 {
                // Closing the window would quit Dim: that may be declined.
                let t = self.insert_tab(None);
                self.activate(t);
                self.show_start_page();
                self.layout();
                return request_quit(self.mtm);
            }
            self.w.window.close();
            return;
        }
        let was_active = i == self.w.active;
        let current = if i < self.w.active { self.w.active - 1 } else { self.w.active.min(self.w.tabs.len() - 1) };
        // The old active view is gone or unchanged; force a clean activate.
        self.w.active = usize::MAX;
        if !was_active {
            self.activate(current);
        } else {
            // Stay in this space: the neighbour to the right, else the left.
            let here: Vec<usize> = (0..self.w.tabs.len()).filter(|&t| self.w.tabs[t].space == space).collect();
            let mate = mate.and_then(|id| self.index_of(id));
            match mate.or_else(|| here.iter().copied().find(|&t| t >= i)).or(here.last().copied()) {
                Some(next) => self.activate(next),
                None => {
                    // Last tab of the space: leave a fresh one in its place.
                    self.w.space = space;
                    let t = self.insert_tab(None);
                    self.activate(t);
                    self.show_start_page();
                }
            }
        }
        self.layout();
        self.save_session();
    }

    /// Move a tab to another space of this window. You stay where you are.
    pub(super) fn move_tab_to_space(&mut self, i: usize, space: usize) {
        if i >= self.w.tabs.len() || space >= self.w.spaces.len() || self.w.tabs[i].space == space {
            return;
        }
        let from = self.w.tabs[i].space;
        let name = self.w.spaces[space].name.clone();
        // The two of a split go together.
        let mate = self.mate(i);
        if mate == Some(self.w.active) {
            self.w.active = i;
        }
        for t in [Some(i), mate].into_iter().flatten() {
            let tab = &mut self.w.tabs[t];
            (tab.space, tab.folder, tab.home, tab.home_title) = (space, None, None, None);
            if let Some(web) = &tab.web {
                web.removeFromSuperview();
            }
        }
        if i == self.w.active {
            // Something else in the space left behind takes its place.
            let here: Vec<usize> = (0..self.w.tabs.len()).filter(|&t| self.w.tabs[t].space == from).collect();
            self.w.active = usize::MAX;
            match here.iter().copied().find(|&t| t > i).or(here.last().copied()) {
                Some(next) => self.activate(next),
                None => {
                    self.w.space = from;
                    let t = self.insert_tab(None);
                    self.activate(t);
                    self.show_start_page();
                }
            }
        }
        self.w.space_last.insert(space, self.w.tabs[i].id);
        self.animated(|a| a.layout());
        self.set_notice(&format!("moved to {name}"));
        self.save_session();
    }

    /// Move a tab to another window (`None`: a new one) and go there.
    pub(super) fn move_tab_to_window(&mut self, i: usize, target: Option<isize>) {
        if i >= self.w.tabs.len() || target == Some(self.w.id) {
            return;
        }
        let source = self.w.id;
        // A private tab must not surface in an ordinary window, or the
        // other way round: their site data is kept apart.
        let private = match target {
            Some(id) => match self.others.iter().find(|w| w.id == id) {
                Some(w) => w.private,
                None => return,
            },
            None => self.w.private,
        };
        if private != self.w.private {
            self.set_notice("tabs cannot move between private and ordinary windows");
            return;
        }
        let space = self.w.tabs[i].space;
        let store = self.site_store();
        let mate = self.mate(i).map(|m| self.w.tabs[m].id);
        let mut tab = self.w.tabs.remove(i);
        if let Some(web) = &tab.web {
            web.removeFromSuperview();
        }
        tab.view.pill.removeFromSuperview();
        tab.view.pill.setAlphaValue(1.0);
        if self.w.hover_tab == Some(tab.id) {
            self.w.hover_tab = None;
        }
        self.sync_ext();
        unsafe { self.ext_controller.didCloseTab_windowIsClosing(&ExtTab::proto(&tab.ext), false) };
        // Open the destination first if it is new, so the source is never
        // the last window when it loses its last tab.
        let dest = match target {
            Some(id) => id,
            None => {
                self.open_window(None, private);
                if private {
                    // It stays signed in, and so do the tabs opened next to it.
                    self.w.store = std::cell::OnceCell::from(store);
                }
                self.w.id
            }
        };
        self.focus(source);
        self.after_tab_left(i, space, mate);
        self.save_session();
        self.focus(dest);
        // A window made for this tab starts with a blank one: drop it.
        let fresh = target.is_none();
        tab.space = self.w.space;
        tab.folder = None;
        tab.home = None;
        tab.home_title = None;
        let id = tab.id;
        let parent: &NSView = if self.config.vertical_tabs { &self.w.strip } else { &self.w.tabbar };
        parent.addSubview(&tab.view.pill);
        self.w.tabs.push(tab);
        self.sync_ext();
        if let Some(t) = self.index_of(id) {
            unsafe { self.ext_controller.didOpenTab(&ExtTab::proto(&self.w.tabs[t].ext)) };
            self.activate(t);
        }
        if fresh
            && let Some(blank) = self.w.tabs.iter().position(|t| t.id != id && t.url.is_empty() && t.pending.is_none()) {
                self.remove_tab(blank);
            }
        self.layout();
        self.w.window.makeKeyAndOrderFront(None);
        self.key = self.w.id;
        self.save_session();
    }

    pub(super) fn index_of(&self, id: u32) -> Option<usize> {
        self.w.tabs.iter().position(|t| t.id == id)
    }

    pub(super) fn index_of_web(&self, ptr: usize) -> Option<usize> {
        self.w.tabs.iter().position(|t| t.holds(ptr))
    }

    pub(super) fn web_changed(&mut self, id: u32) {
        let Some(i) = self.index_of(id) else { return };
        let tab = &mut self.w.tabs[i];
        let Some(web) = tab.web.as_ref().filter(|_| tab.pending.is_none()) else { return };
        let (title, loading, progress) = unsafe {
            (
                web.title().map(|s| s.to_string()).unwrap_or_default(),
                web.isLoading() && !tab.nav.stayed,
                web.estimatedProgress(),
            )
        };
        if loading && !tab.loading {
            tab.started = Some(Instant::now());
            tab.load_ms = None;
            tab.blocked = 0;
        }
        if !loading && tab.loading {
            tab.load_ms = tab.started.take().map(|t| t.elapsed().as_millis());
        }
        tab.loading = loading;
        tab.progress = progress;
        tab.playing = web.respondsToSelector(sel!(_isPlayingAudio)) && unsafe { msg_send![&**web, _isPlayingAudio] };
        tab.update_address();
        if tab.title != title {
            tab.title = title;
            if let (Some(at), false) = (tab.site_showing(), self.w.private) {
                self.history.set_title(&at, &tab.title);
            }
        }
        if let Some((at, new)) = tab.moved_within() {
            if new && !self.w.private {
                self.history.record(&at, &self.w.tabs[i].title);
            }
            self.save_session();
        }
        unsafe {
            self.ext_controller.didChangeTabProperties_forTab(
                WKWebExtensionTabChangedProperties::Title | WKWebExtensionTabChangedProperties::URL | WKWebExtensionTabChangedProperties::Loading,
                &ExtTab::proto(&self.w.tabs[i].ext),
            );
        }
        self.paint_tabs();
        if i == self.w.active {
            self.refresh_status();
        }
    }

    pub(super) fn finished(&mut self, ptr: usize) {
        let Some(i) = self.index_of_web(ptr) else { return };
        let (id, title) = (self.w.tabs[i].id, self.w.tabs[i].title.clone());
        self.start_page_loaded(i);
        self.w.tabs[i].arrived();
        // Not Dim's own pages.
        let (Some(url), Some(web)) = (self.w.tabs[i].site_showing(), self.w.tabs[i].web.clone()) else { return self.save_session() };
        if !self.w.private {
            self.history.record(&url, &title);
        }
        // Ask the page for its icon; WebKit has no favicon API.
        let js = "(()=>{const l=[...document.querySelectorAll('link[rel~=\"icon\"],link[rel=\"apple-touch-icon\"]')];\
            const s=l.find(x=>/32|48|64/.test(x.sizes))||l[0];\
            return s?s.href:(location.protocol.startsWith('http')?location.origin+'/favicon.ico':'')})()";
        let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
            let url = unsafe { value.as_ref() }
                .and_then(|v| v.downcast_ref::<NSString>())
                .map(|s| s.to_string())
                .unwrap_or_default();
            dispatch(Event::IconUrl(id, url));
        });
        unsafe { web.evaluateJavaScript_completionHandler(&ns(js), Some(&block)) };
        self.save_session();
    }

    /// Indices of the tabs in the current space, in order.
    pub(super) fn visible(&self) -> Vec<usize> {
        self.display_order(false)
    }

    /// Tabs of the current space in the order they are shown: folder by
    /// folder, then the loose ones. `all` includes collapsed folders.
    pub(super) fn display_order(&self, all: bool) -> Vec<usize> {
        let here = |t: &usize| self.w.tabs[*t].space == self.w.space;
        let known = |f: u32| self.w.folders.iter().any(|d| d.id == f && d.space == self.w.space);
        let mut out = Vec::new();
        for f in self.w.folders.iter().filter(|f| f.space == self.w.space && (all || f.open)) {
            out.extend((0..self.w.tabs.len()).filter(here).filter(|&t| self.w.tabs[t].folder == Some(f.id)));
        }
        out.extend((0..self.w.tabs.len()).filter(here).filter(|&t| self.w.tabs[t].folder.map(|f| !known(f)).unwrap_or(true)));
        out
    }

    /// Move the tab at `from` so it sits where `to` is, keeping the active
    /// tab active.
    pub(super) fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.w.tabs.len() || to >= self.w.tabs.len() {
            return;
        }
        let active = self.w.tabs.get(self.w.active).map(|t| t.id);
        let tab = self.w.tabs.remove(from);
        self.w.tabs.insert(to, tab);
        if let Some(i) = active.and_then(|id| self.index_of(id)) {
            self.w.active = i;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://me@A.example:8080/x?y"), "a.example");
        assert_eq!(host_of("http://[::1]:8080/"), "::1");
        assert_eq!(host_of("http://localhost"), "localhost");
        assert_eq!(host_of("about:blank"), "about");
        assert_eq!(host_of(""), "");
    }
}
