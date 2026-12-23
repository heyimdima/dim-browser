//! Clearing what sites have stored.

use super::*;

impl App {
    /// Ask before something that cannot be undone. Tests say yes.
    pub(super) fn confirm(&self, title: &str, detail: &str, button: &str) -> bool {
        if self.test {
            return true;
        }
        let alert = NSAlert::new(self.mtm);
        alert.setMessageText(&ns(title));
        alert.setInformativeText(&ns(detail));
        alert.addButtonWithTitle(&ns(button));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        alert.runModal() == NSAlertFirstButtonReturn
    }

    /// Where ordinary windows keep site data.
    pub(super) fn normal_store(&self) -> Retained<WKWebsiteDataStore> {
        if self.ephemeral { memory_store(self.mtm) } else { data_store(self.mtm) }
    }

    /// Where the current window keeps site data: each private one has its own.
    pub(super) fn site_store(&self) -> Retained<WKWebsiteDataStore> {
        if !self.w.private {
            return self.normal_store();
        }
        self.w.store.get_or_init(|| unsafe { WKWebsiteDataStore::nonPersistentDataStore(self.mtm) }).clone()
    }

    /// Remove cookies, storage and caches of every site.
    pub(super) fn clear_all_site_data(&mut self) {
        if !self.confirm("Clear all website data?", "You will be signed out of sites, and what they stored on this Mac will be removed.", "Clear Data") {
            return;
        }
        let types = unsafe { WKWebsiteDataStore::allWebsiteDataTypes(self.mtm) };
        let mut stores = vec![self.normal_store()];
        if self.w.private {
            stores.push(self.site_store());
        }
        // What pages store goes site by site: WebKit lists websites only,
        // while clearing it whole would also take what extensions keep there
        // (a password manager's sign-in).
        let stored = unsafe {
            [
                WKWebsiteDataTypeLocalStorage,
                WKWebsiteDataTypeSessionStorage,
                WKWebsiteDataTypeIndexedDBDatabases,
                WKWebsiteDataTypeWebSQLDatabases,
                WKWebsiteDataTypeServiceWorkerRegistrations,
                WKWebsiteDataTypeFetchCache,
                WKWebsiteDataTypeFileSystem,
            ]
        };
        let stored = NSSet::from_slice(&stored);
        let rest: Vec<Retained<NSString>> = types.iter().filter(|t| !stored.containsObject(t)).collect();
        let rest = NSSet::from_retained_slice(&rest);
        // Two steps for each store.
        let left = std::rc::Rc::new(Cell::new(stores.len() * 2));
        let done = RcBlock::new(move || {
            left.set(left.get() - 1);
            if left.get() == 0 {
                dispatch(Event::DataCleared("website data cleared".into(), None));
            }
        });
        for store in stores {
            unsafe { store.removeDataOfTypes_modifiedSince_completionHandler(&rest, &NSDate::distantPast(), &done) };
            let (store2, stored2, done) = (store.clone(), stored.clone(), done.clone());
            let found = RcBlock::new(move |records: std::ptr::NonNull<NSArray<WKWebsiteDataRecord>>| {
                unsafe { store2.removeDataOfTypes_forDataRecords_completionHandler(&stored2, records.as_ref(), &done) };
            });
            unsafe { store.fetchDataRecordsOfTypes_completionHandler(&stored, &found) };
        }
    }

    /// Remove cookies, storage and caches of the site on screen.
    pub(super) fn clear_site_data(&mut self) {
        let Some(tab) = self.w.tabs.get(self.w.active) else { return };
        let Some(host) = tab.site_showing().map(|u| host_of(&u)).filter(|h| !h.is_empty()) else {
            return self.set_notice("no site here to clear");
        };
        let id = tab.id;
        let store = match &tab.web {
            Some(web) => unsafe { web.configuration().websiteDataStore() },
            None => self.site_store(),
        };
        let types = unsafe { WKWebsiteDataStore::allWebsiteDataTypes(self.mtm) };
        let (store2, types2) = (store.clone(), types.clone());
        let found = RcBlock::new(move |records: std::ptr::NonNull<NSArray<WKWebsiteDataRecord>>| {
            let records = unsafe { records.as_ref() };
            let names: Vec<String> = records.iter().map(|r| unsafe { r.displayName() }.to_string()).collect();
            let Some(name) = record_for(&host, &names).map(str::to_string) else {
                return dispatch(Event::DataCleared(format!("{host} has stored nothing"), None));
            };
            let mine: Vec<Retained<WKWebsiteDataRecord>> = records.iter().filter(|r| unsafe { r.displayName() }.to_string() == name).collect();
            let done = RcBlock::new(move || dispatch(Event::DataCleared(format!("cleared data for {name}"), Some(id))));
            unsafe { store2.removeDataOfTypes_forDataRecords_completionHandler(&types2, &NSArray::from_retained_slice(&mine), &done) };
        });
        unsafe { store.fetchDataRecordsOfTypes_completionHandler(&types, &found) };
    }
}

/// Which of WebKit's records holds what `host` stored. They are named after
/// whole sites ("bbc.co.uk" for "www.bbc.co.uk"), or a host that has none
/// (an IP address, "localhost"). The longest name that fits is the site's.
fn record_for<'a>(host: &str, names: &'a [String]) -> Option<&'a str> {
    let host = host.trim_matches(['[', ']', '.']).to_ascii_lowercase();
    let number = host.contains(':') || host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let fits = |name: &str| {
        let name = name.trim_matches(['[', ']', '.']).to_ascii_lowercase();
        // "com" and "co.uk" are nobody's: all their sites end that way.
        let shared = match name.split('.').collect::<Vec<_>>()[..] {
            [_] => true,
            [kind, country] => country.len() == 2 && ["co", "com", "org", "net", "ac", "gov", "edu", "or", "ne", "go", "gob", "gouv"].contains(&kind),
            _ => false,
        };
        name == host || !number && !shared && host.strip_suffix(&name).is_some_and(|sub| sub.ends_with('.'))
    };
    names.iter().map(String::as_str).filter(|n| fits(n)).max_by_key(|n| n.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_gets_its_own_record() {
        let names: Vec<String> = ["netflix.com", "x.com", "com", "co.uk", "bbc.co.uk", "theguardian.co.uk", "127.0.0.1", "0.1", "10.127.0.0.1", "localhost", "[::1]", "Local documents on your computer"].map(String::from).into();
        let of = |host: &str| record_for(host, &names);
        assert_eq!(of("x.com"), Some("x.com"));
        assert_eq!(of("www.X.com"), Some("x.com"));
        assert_eq!(of("netflix.com"), Some("netflix.com"));
        assert_eq!(of("flix.com"), None);
        assert_eq!(of("www.bbc.co.uk"), Some("bbc.co.uk"));
        assert_eq!(of("itv.co.uk"), None);
        assert_eq!(of("127.0.0.1"), Some("127.0.0.1"));
        assert_eq!(of("10.0.0.1"), None);
        assert_eq!(of("localhost"), Some("localhost"));
        assert_eq!(of("app.localhost"), None);
        assert_eq!(of("::1"), Some("[::1]"));
        assert_eq!(of(""), None);
    }

    #[test]
    fn the_longest_name_wins() {
        let names = ["github.io".to_string(), "dim.github.io".to_string()];
        assert_eq!(record_for("dim.github.io", &names), Some("dim.github.io"));
        assert_eq!(record_for("a.dim.github.io", &names), Some("dim.github.io"));
    }
}
