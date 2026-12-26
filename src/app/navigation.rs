//! Where a tab is and where it is going: which address to show, Dim's own
//! pages, pages that fail or crash, and going back, forward and again.

use super::*;
use crate::handler::Leaf;
use std::time::Duration;

/// Crashes this close together mean the page itself is the trouble.
const CRASH_WINDOW: Duration = Duration::from_secs(60);

/// What Dim knows of a tab's navigations.
#[derive(Default)]
pub(super) struct Nav {
    /// Where the user sent the tab, until that is on screen. Its address may
    /// show at once; one a page chose waits until the page is there.
    asked: Option<Retained<WKNavigation>>,
    /// The page of Dim's own in the tab, or on its way there.
    own: Option<Own>,
    /// A web page opened this tab and may still be able to script it.
    pub(super) popup: bool,
    /// A page opened this tab, by script or by a link.
    pub(super) by_page: bool,
    /// The user clicked or typed in the page on screen.
    pub(super) touched: bool,
    /// Where it was when it had loaded, or went from there without loading
    /// another: its place in the list of pages, and its address.
    at: Option<(Retained<WKBackForwardListItem>, String)>,
    /// The bad certificate the error page offers to accept.
    offer: Option<Offer>,
    /// The user chose to stay on the page: WebKit goes on "loading" the one
    /// that is not coming, until the next navigation.
    pub(super) stayed: bool,
    /// When its page crashed lately.
    crashes: Vec<Instant>,
    /// Pop-ups stopped on this page, and the address of the last.
    pub(super) blocked: usize,
    pub(super) blocked_url: Option<String>,
}

/// One of Dim's own pages. Its address is random and known to nobody else,
/// so a link that comes from there comes from Dim; and as its origin is
/// nobody's, a page that opened the tab cannot look inside.
struct Own {
    url: String,
    /// Loading it, until it is on screen.
    coming: Option<Retained<WKNavigation>>,
}

struct Offer {
    site: (String, isize),
    leaf: Leaf,
    /// Only the link on this very error page carries it.
    word: String,
}

thread_local! {
    /// Own pages about to load: the only `dim://` addresses let through.
    static EXPECTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Certificates the user chose to accept, for this run only.
    static CERT_OK: RefCell<HashMap<(String, isize), Leaf>> = RefCell::new(HashMap::new());
}

/// Is this the load of a page Dim just made? (Once: then it is forgotten.)
pub fn own_page_expected(url: &str) -> bool {
    EXPECTED.with_borrow_mut(|e| e.iter().position(|u| u == url).map(|i| e.remove(i)).is_some())
}

/// Did the user accept a bad certificate for this host at all? (Most sites
/// need no closer look at theirs.)
pub fn cert_accepted_for(host: &str) -> bool {
    CERT_OK.with_borrow(|c| c.keys().any(|k| k.0 == host.trim_matches(['[', ']'])))
}

/// Did the user accept this very certificate for the site?
pub fn cert_allowed(host: &str, port: isize, leaf: Leaf) -> bool {
    CERT_OK.with_borrow(|c| c.get(&(host.trim_matches(['[', ']']).to_string(), port)) == Some(&leaf))
}

/// The host and port a secure address leads to.
fn secure_site(url: &str) -> Option<(String, isize)> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let port = authority.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(443);
    Some((host_of(url), port)).filter(|s| !s.0.is_empty())
}

/// Can others on the network read or change what is shown from here?
fn not_secure(url: &str) -> bool {
    omnibox::unencrypted(url) || secure_site(url).is_some_and(|s| CERT_OK.with_borrow(|c| c.contains_key(&s)))
}

/// The address of the page a web view is showing. Its `URL` is already that
/// of the page it is going to. The property is not public: without it, the
/// address runs ahead of the page.
fn showing(web: &WKWebView) -> String {
    let url: Option<Retained<NSURL>> = unsafe {
        if web.respondsToSelector(sel!(_committedURL)) { msg_send![web, _committedURL] } else { web.URL() }
    };
    url.and_then(|u| u.absoluteString()).map(|s| omnibox::without_login(s.to_string())).unwrap_or_default()
}

/// Is it another part of the same page that this address leads to? (Not when
/// a site keeps its pages apart that way: "#/inbox".)
fn same_page(was: &str, now: &str) -> bool {
    let (a, b) = (was.split_once('#').unwrap_or((was, "")), now.split_once('#').unwrap_or((now, "")));
    a.0 == b.0 && !a.1.starts_with(['/', '!']) && !b.1.starts_with(['/', '!'])
}

/// The host of the page a web view is showing.
pub fn page_host(web: &WKWebView) -> String {
    host_of(&showing(web))
}

/// Where a web view is going, or is.
fn heading(web: &WKWebView) -> String {
    unsafe { web.URL() }.and_then(|u| u.absoluteString()).map(|s| omnibox::without_login(s.to_string())).unwrap_or_default()
}

fn is(nav: &Option<Retained<WKNavigation>>, ptr: usize) -> bool {
    nav.as_ref().is_some_and(|n| Retained::as_ptr(n) as usize == ptr)
}

impl Tab {
    /// Nothing of Dim's own is in the tab any more.
    fn leave_own(&mut self) {
        self.internal = None;
        self.failed = None;
        self.nav.own = None;
        self.nav.offer = None;
    }

    /// Is this the address of the page of Dim's own that it shows?
    pub(super) fn is_own(&self, page: &str) -> bool {
        self.nav.own.as_ref().is_some_and(|o| o.url == page)
    }

    /// Forget where it was going: it is asleep, or starts anew.
    pub(super) fn reset_nav(&mut self) {
        self.leave_own();
        self.nav.asked = None;
        self.nav.blocked = 0;
        self.nav.blocked_url = None;
        self.nav.touched = false;
        self.nav.at = None;
    }

    /// The page on screen, unless it is blank or Dim's own.
    pub(super) fn site_showing(&self) -> Option<String> {
        self.web.as_ref().map(|web| showing(web)).filter(|u| !u.is_empty() && !u.starts_with("about:") && !u.starts_with("dim:"))
    }

    /// The page has loaded.
    pub(super) fn arrived(&mut self) {
        let item = self.web.as_ref().and_then(|web| unsafe { web.backForwardList().currentItem() });
        self.nav.at = item.zip(self.site_showing());
    }

    /// The page went to another address without loading one, as many sites do
    /// from page to page: that address, and whether it is another page rather
    /// than a new address for this one.
    pub(super) fn moved_within(&mut self) -> Option<(String, bool)> {
        let (item, was) = self.nav.at.as_ref()?;
        let now = self.site_showing().filter(|now| now != was)?;
        let place = unsafe { self.web.as_ref()?.backForwardList().currentItem() }?;
        let new = !std::ptr::eq(&*place, &**item) && !same_page(was, &now);
        self.nav.at = Some((place, now.clone()));
        Some((now, new))
    }

    /// Did no page ever come up in it? (A page that opened it may still have
    /// written something there.)
    pub(super) fn is_empty(&self) -> bool {
        self.nav.own.is_none() && self.pending.is_none() && self.web.as_ref().is_some_and(|web| ["", "about:blank"].contains(&showing(web).as_str()) && unsafe { web.backForwardList().currentItem() }.is_none())
    }

    /// Should its address come with a warning?
    pub(super) fn warns(&self) -> bool {
        self.failed.is_none() && not_secure(&self.url)
    }

    /// What to say in place of an address, when the tab has none to show.
    pub(super) fn no_address(&self) -> &'static str {
        if !self.url.is_empty() || self.nav.own.is_some() || self.pending.is_some() {
            return "";
        }
        // Not where it is going: the page that opened it can write in it
        // for as long as it likes.
        match (self.web.as_ref().map(|web| showing(web)).unwrap_or_default().as_str(), self.loading) {
            ("about:blank", _) => "about:blank",
            ("", true) => "opening…",
            _ => "",
        }
    }

    /// Can it go back? From one of Dim's own pages, which WebKit does not
    /// count, that is to the page before it.
    pub(super) fn can_go_back(&self) -> bool {
        self.web.as_ref().is_some_and(|web| unsafe { web.canGoBack() || (self.nav.own.is_some() && web.backForwardList().currentItem().is_some()) })
    }

    /// Work out the address to show, from what the web view says.
    pub(super) fn update_address(&mut self) {
        if !self.loading {
            self.nav.asked = None;
        }
        let Some(web) = &self.web else { return };
        let (at, going) = (showing(web), heading(web));
        match &self.nav.own {
            Some(own) if own.coming.is_some() => return,
            Some(own) if self.nav.asked.is_none() && own.url == at => {
                self.url = match (&self.failed, self.internal) {
                    (Some(url), _) => url.clone(),
                    (_, Some("history")) => "dim://history".into(),
                    _ => String::new(),
                };
                return;
            }
            _ => {}
        }
        if self.nav.asked.is_some() {
            // Follows redirects on the way.
            if !going.is_empty() && !going.starts_with("about:") && !going.starts_with("dim:") {
                self.url = going;
            }
        } else if at.is_empty() {
            // Nothing arrived yet. What the user typed may stay, but not
            // where another page can write under it.
            if self.nav.popup {
                self.url.clear();
            }
        } else if at == "about:blank" || at.starts_with("dim:") {
            self.url.clear();
        } else {
            self.url = at;
        }
    }
}

impl App {
    /// Show a page Dim made itself in tab `i`. Set what it is first.
    pub(super) fn show_own(&mut self, i: usize, html: &str) {
        if i >= self.w.tabs.len() {
            return;
        }
        let web = self.wake(i);
        let tab = &mut self.w.tabs[i];
        let url = format!("dim://{}/", new_host());
        EXPECTED.with_borrow_mut(|e| {
            // Those that never came to load.
            let extra = e.len().saturating_sub(20);
            e.drain(..extra);
            e.push(url.clone());
        });
        tab.pending = None;
        tab.nav.stayed = false;
        tab.nav.asked = None;
        let coming = unsafe { web.loadHTMLString_baseURL(&ns(html), NSURL::URLWithString(&ns(&url)).as_deref()) };
        tab.nav.own = Some(Own { url, coming });
    }

    /// Send a tab to an address the user chose.
    pub(super) fn go_to(&mut self, i: usize, url: &str) {
        if i >= self.w.tabs.len() {
            return;
        }
        let web = self.wake(i);
        let tab = &mut self.w.tabs[i];
        tab.pending = None;
        tab.nav.stayed = false;
        tab.url = omnibox::without_login(url.to_string());
        if let Some(u) = NSURL::URLWithString(&ns(url)) {
            tab.nav.asked = unsafe { web.loadRequest(&NSURLRequest::requestWithURL(&u)) };
        }
    }

    pub(super) fn go_back(&mut self, i: usize) {
        let Some(tab) = self.w.tabs.get(i) else { return };
        let Some(web) = &tab.web else { return };
        let list = unsafe { web.backForwardList() };
        // One of Dim's own pages is not in WebKit's list: the page before
        // it is the one WebKit still counts as current.
        let under = tab.nav.own.as_ref().and_then(|_| unsafe { list.currentItem() });
        let nav = match under {
            Some(item) => unsafe { web.goToBackForwardListItem(&item) },
            None => unsafe { web.goBack() },
        };
        self.started_by_user(i, nav);
    }

    pub(super) fn go_forward(&mut self, i: usize) {
        let Some(web) = self.w.tabs.get(i).and_then(|t| t.web.as_ref()) else { return };
        let nav = unsafe { web.goForward() };
        self.started_by_user(i, nav);
    }

    fn started_by_user(&mut self, i: usize, nav: Option<Retained<WKNavigation>>) {
        if nav.is_some() {
            self.w.tabs[i].nav.stayed = false;
            self.w.tabs[i].nav.asked = nav;
            let id = self.w.tabs[i].id;
            self.web_changed(id);
        }
    }

    pub(super) fn reload_tab(&mut self, i: usize, hard: bool) {
        let Some(tab) = self.w.tabs.get(i) else { return };
        let Some(web) = &tab.web else { return };
        // While a page is still on its way, WebKit's reload would reload the
        // page being left (for a tab just woken, a blank placeholder). Ask
        // again for where the tab is going.
        let again = if tab.nav.asked.is_some() || tab.nav.own.is_none() && showing(web).is_empty() {
            Some(tab.url.clone()).filter(|u| !u.is_empty())
        } else {
            tab.failed.clone()
        };
        if let Some(url) = again {
            return self.load(i, &url);
        }
        match tab.internal {
            Some("history") => self.show_history(i),
            Some("welcome") => self.show_welcome(i, false),
            Some("start") => self.show_start_page_in(i),
            Some(_) => {}
            None => {
                let nav = unsafe { if hard { web.reloadFromOrigin() } else { web.reload() } };
                self.started_by_user(i, nav);
            }
        }
    }

    /// A navigation began. If it is not the one the user asked for, a page
    /// has taken over, and its destination waits until it is there.
    pub(super) fn nav_started(&mut self, ptr: usize, nav: usize) {
        let Some(i) = self.index_of_web(ptr) else { return };
        let tab = &mut self.w.tabs[i];
        tab.nav.stayed = false;
        if tab.nav.asked.is_some() && !is(&tab.nav.asked, nav) {
            tab.nav.asked = None;
            let id = tab.id;
            self.web_changed(id);
        }
    }

    /// A page took the place of the one before.
    pub(super) fn nav_committed(&mut self, ptr: usize, nav: usize) {
        let Some(i) = self.index_of_web(ptr) else { return };
        let tab = &mut self.w.tabs[i];
        if is(&tab.nav.asked, nav) {
            tab.nav.asked = None;
            crate::dialogs::unmute(ptr, None);
        }
        let at = tab.web.as_ref().map(|web| showing(web)).unwrap_or_default();
        crate::dialogs::unmute(ptr, Some(&host_of(&at)));
        tab.nav.touched = false;
        tab.nav.at = None;
        tab.nav.blocked = 0;
        tab.nav.blocked_url = None;
        match &mut tab.nav.own {
            Some(own) if own.url == at => own.coming = None,
            // An older page got through just before Dim's own.
            Some(own) if own.coming.is_some() => {}
            Some(_) => tab.leave_own(),
            None => {}
        }
        let id = tab.id;
        self.web_changed(id);
        self.sync_clear();
    }

    pub(super) fn failed(&mut self, ptr: usize, nav: usize, url: String, message: String, code: i64, leaf: Option<Leaf>) {
        let Some(i) = self.index_of_web(ptr) else { return };
        self.fill_blank(i);
        let tab = &mut self.w.tabs[i];
        let ours = is(&tab.nav.asked, nav);
        if tab.nav.own.as_ref().is_some_and(|o| is(&o.coming, nav)) {
            tab.leave_own();
        }
        // -999 is "cancelled" and 102 is WebKit's "frame load interrupted":
        // both mean something else took over (another page, a download), not
        // that this one failed.
        if code == -999 || code == 102 {
            if ours {
                tab.nav.asked = None;
            }
            if code == 102 && tab.web.as_ref().is_none_or(|web| showing(web).is_empty()) {
                tab.url.clear();
            }
            let id = tab.id;
            return self.web_changed(id);
        }
        // The user is already on the way to somewhere else, or there.
        if tab.nav.asked.is_some() && !ours || tab.nav.own.as_ref().is_some_and(|o| o.coming.is_some()) {
            return;
        }
        let shown = if url.is_empty() { tab.url.clone() } else { omnibox::without_login(url) };
        // Bad date, untrusted, unknown root, not yet valid.
        let bad = (-1204..=-1201).contains(&code);
        tab.leave_own();
        tab.nav.offer = match (secure_site(&shown), leaf) {
            (Some(site), Some(leaf)) if bad => Some(Offer { site, leaf, word: new_host() }),
            _ => None,
        };
        let html = pages::failed(&message, &shown, bad, tab.nav.offer.as_ref().map(|o| o.word.as_str()));
        tab.failed = Some(shown.clone());
        tab.url = shown;
        self.show_own(i, &html);
        self.refresh();
    }

    /// The user stays on a page with unsaved changes.
    pub(super) fn stayed(&mut self, ptr: usize) {
        let Some(i) = self.index_of_web(ptr) else { return };
        let tab = &mut self.w.tabs[i];
        tab.nav.stayed = true;
        let id = tab.id;
        self.web_changed(id);
    }

    /// "Proceed anyway" was clicked on the error page in tab `i`.
    pub(super) fn cert_proceed(&mut self, i: usize, word: &str) {
        let tab = &mut self.w.tabs[i];
        let (Some(offer), Some(url)) = (tab.nav.offer.take(), tab.failed.clone()) else { return };
        if offer.word == word {
            CERT_OK.with_borrow_mut(|c| c.insert(offer.site, offer.leaf));
            self.load(i, &url);
        }
    }

    /// The process showing a tab's page is gone. The page on screen loads
    /// again, but not for ever; one behind it sleeps until it is wanted.
    pub(super) fn crashed(&mut self, ptr: usize) {
        crate::dialogs::dismiss(ptr);
        let Some(i) = self.index_of_web(ptr) else { return };
        // (Both pages of a split are on screen.)
        let (shown, now) = (self.on_screen().contains(&i), Instant::now());
        let tab = &mut self.w.tabs[i];
        if tab.pending.is_some() {
            return;
        }
        tab.nav.crashes.retain(|t| now - *t < CRASH_WINDOW);
        tab.nav.crashes.push(now);
        let often = tab.nav.crashes.len() > 1;
        if tab.nav.own.is_some() {
            if !often {
                self.reload_tab(i, false);
            }
            return;
        }
        if !shown && !tab.url.is_empty() {
            tab.pending = Some(tab.url.clone());
            tab.loading = false;
            tab.reset_nav();
            tab.drop_web(&self.handler, false);
            tab.ext.sleeps_at(&tab.url, &tab.title);
            return self.paint_tabs();
        }
        if often {
            let url = tab.url.clone();
            tab.leave_own();
            tab.failed = Some(url.clone());
            self.show_own(i, &pages::crashed(&url));
            return self.refresh();
        }
        self.set_notice("the page crashed, loading it again");
        self.reload_tab(i, false);
    }

    /// A page wanted a new tab without a click or key press.
    pub(super) fn popup_blocked(&mut self, ptr: usize, url: String) {
        let Some(i) = self.index_of_web(ptr) else { return };
        let tab = &mut self.w.tabs[i];
        tab.nav.blocked += 1;
        // Dim opens it with more trust than a page has: websites only.
        if url.starts_with("https://") || url.starts_with("http://") {
            tab.nav.blocked_url = Some(url);
        }
        if i == self.w.active {
            self.refresh_status();
        }
    }

    /// Open the pop-up stopped last on this page after all.
    pub(super) fn open_blocked_popup(&mut self) {
        let Some(tab) = self.w.tabs.get_mut(self.w.active) else { return };
        match tab.nav.blocked_url.take() {
            Some(url) => {
                tab.nav.blocked = 0;
                self.add_tab(Some(&url), None, false);
                self.layout();
            }
            None => self.set_notice("no pop-up to open here"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_its_host_and_port() {
        assert_eq!(secure_site("https://a.example/x"), Some(("a.example".into(), 443)));
        assert_eq!(secure_site("https://a.example:8443"), Some(("a.example".into(), 8443)));
        assert_eq!(secure_site("https://[::1]:8443/"), Some(("::1".into(), 8443)));
        assert_eq!(secure_site("http://a.example/"), None);
    }

    #[test]
    fn parts_of_a_page_are_not_pages() {
        assert!(same_page("https://a.example/x", "https://a.example/x#part"));
        assert!(same_page("https://a.example/x#one", "https://a.example/x#two"));
        assert!(!same_page("https://a.example/x", "https://a.example/y"));
        assert!(!same_page("https://a.example/#/inbox", "https://a.example/#/sent"));
        assert!(!same_page("https://a.example/", "https://a.example/#!/sent"));
    }

    #[test]
    fn own_pages_load_once() {
        EXPECTED.with_borrow_mut(|e| e.push("dim://x/".into()));
        assert!(!own_page_expected("dim://y/"));
        assert!(own_page_expected("dim://x/"));
        assert!(!own_page_expected("dim://x/"));
    }
}
