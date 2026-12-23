//! Ad and tracker blocking: which rule lists are in force.

use super::*;

/// Where compiled block lists are kept; also one per profile.
pub(super) fn rule_store(mtm: MainThreadMarker) -> Option<Retained<WKContentRuleListStore>> {
    match std::env::var_os("DIM_DATA_DIR") {
        Some(dir) => {
            let dir = std::path::PathBuf::from(dir).join("rules");
            let url = NSURL::fileURLWithPath_isDirectory(&ns(&dir.to_string_lossy()), true);
            unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm) }
        }
        None => unsafe { WKContentRuleListStore::defaultStore(mtm) },
    }
}

/// What to do with a rule list once WebKit has it (or could not make it).
type Done = fn(Option<Retained<WKContentRuleList>>);

/// Fetch a compiled rule list, compiling it only when its rules changed.
fn compiled(store: &Retained<WKContentRuleListStore>, json: String, done: Done) {
    let id = ns(&blocker::identifier(&json));
    let (store2, id2) = (store.clone(), id.clone());
    let found = RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| {
        if let Some(list) = unsafe { Retained::retain(list) } {
            return done(Some(list));
        }
        let compiled = RcBlock::new(move |list: *mut WKContentRuleList, err: *mut NSError| {
            if let Some(err) = unsafe { err.as_ref() } {
                eprintln!("dim: block list did not compile: {}", err.localizedDescription());
            }
            done(unsafe { Retained::retain(list) });
        });
        unsafe { store2.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(&id2), Some(&ns(&json)), Some(&compiled)) };
    });
    unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&id), Some(&found)) };
}

impl App {
    /// The built-in hosts, and the user's own from `blocklist.txt`.
    pub(super) fn load_rules(&mut self) {
        let Some(store) = rule_store(self.mtm) else { return };
        compiled(&store, blocker::built_in(), |list| dispatch(Event::Rules(list)));
        if let Some(json) = blocker::own(&self.data_dir) {
            compiled(&store, json, |list| dispatch(Event::OwnRules(list)));
        }
    }

    /// The lists in force: the full filter lists when we have them, otherwise
    /// the built-in hosts. (Not both: the full lists make exceptions, which
    /// cannot undo another list's blocks.) The user's own hosts always.
    pub(super) fn active_rules(&self) -> Vec<Retained<WKContentRuleList>> {
        if !self.config.block_trackers {
            return Vec::new();
        }
        let general = if self.full.is_empty() { self.rules.as_slice() } else { &self.full };
        general.iter().chain(&self.own_rules).cloned().collect()
    }

    /// The user switched blocking on or off.
    pub(super) fn set_blocking(&mut self, on: bool) {
        self.config.block_trackers = on;
        self.apply_rules();
        self.look_at_lists();
    }

    /// Load the full lists WebKit compiled earlier; rebuild when they are
    /// missing or old.
    pub(super) fn load_full_rules(&mut self) {
        if let Some(store) = rule_store(self.mtm).filter(|_| self.may_fetch()) {
            // (Those an older Dim made are left, and made again below.)
            let ids = Some(blocker::active_ids(&self.data_dir)).filter(|ids| blocker::current(ids)).unwrap_or_default();
            self.full_expected = ids.len();
            for id in ids {
                let key = id.clone();
                let block = RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| {
                    dispatch(Event::FullRule { id: key.clone(), list: unsafe { Retained::retain(list) }, rules: 0, fresh: false });
                });
                unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&ns(&id)), Some(&block)) };
            }
        }
        // With some on their way, once those are here.
        self.look_at_lists();
        // The hour does not pass while the Mac sleeps.
        let woke = RcBlock::new(|_: std::ptr::NonNull<NSNotification>| dispatch(Event::Woke));
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // Kept for as long as Dim runs.
        std::mem::forget(unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceDidWakeNotification), None, None, &woke) });
    }

    /// Tests need no lists unless they say so.
    fn may_fetch(&self) -> bool {
        !self.test || std::env::var_os("DIM_FILTER_LISTS").is_some()
    }

    /// Refresh the full lists if they are missing or old, and look again
    /// later: in an hour, or sooner if they could not be fetched. Nothing is
    /// fetched while blocking is off.
    pub(super) fn look_at_lists(&mut self) {
        if let Some(timer) = self.lists_timer.take() {
            timer.invalidate();
        }
        if !self.config.block_trackers || self.full_building || self.full_expected > 0 || !self.may_fetch() {
            return;
        }
        if self.full.is_empty() || blocker::stale(&self.data_dir) {
            return self.build_full_rules();
        }
        self.look_in(blocker::LOOK_EVERY);
    }

    fn look_in(&mut self, wait: std::time::Duration) {
        let look = RcBlock::new(|_: std::ptr::NonNull<NSTimer>| dispatch(Event::LookAtLists));
        let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(wait.as_secs_f64(), false, &look) };
        timer.setTolerance(wait.as_secs_f64() / 10.0);
        if let Some(old) = self.lists_timer.replace(timer) {
            old.invalidate();
        }
    }

    /// The Mac woke up: lists may have grown old, or can be fetched now.
    pub(super) fn woke(&mut self) {
        self.lists_failed = 0;
        // Give the network a moment to come back.
        self.look_in(std::time::Duration::from_secs(if self.test { 0 } else { 15 }));
    }

    /// The lists are in force, or could not be made: plan the next look.
    fn lists_done(&mut self, well: bool) {
        self.full_building = false;
        if well {
            self.lists_failed = 0;
            return self.look_in(blocker::LOOK_EVERY);
        }
        self.lists_failed += 1;
        self.look_in(blocker::retry_after(self.lists_failed));
    }

    fn build_full_rules(&mut self) {
        let (dir, have) = (self.data_dir.clone(), !self.full.is_empty());
        let work = move || {
            let built = blocker::build_full(&dir, have);
            dispatch2::DispatchQueue::main().exec_async(move || dispatch(Event::FullBuilt(built)));
        };
        self.full_building = std::thread::Builder::new().name("dim-filters".into()).spawn(work).is_ok();
    }

    pub(super) fn full_built(&mut self, built: blocker::Built) {
        self.lists_complete = built.complete;
        let ids: Vec<String> = built.chunks.iter().map(|c| c.id.clone()).collect();
        let same = !self.full.is_empty() && ids == blocker::active_ids(&self.data_dir);
        let store = rule_store(self.mtm).filter(|_| !ids.is_empty() && !same);
        let Some(store) = store else { return self.lists_done(built.complete) };
        self.full_pending.clear();
        self.full_expected = ids.len();
        for chunk in built.chunks {
            let (key, rules) = (chunk.id.clone(), chunk.rules);
            let block = RcBlock::new(move |list: *mut WKContentRuleList, err: *mut NSError| {
                if let Some(err) = unsafe { err.as_ref() } {
                    eprintln!("dim: filter list did not compile: {}", err.localizedDescription());
                }
                dispatch(Event::FullRule { id: key.clone(), list: unsafe { Retained::retain(list) }, rules, fresh: true });
            });
            unsafe { store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(&ns(&chunk.id)), Some(&ns(&chunk.json)), Some(&block)) };
        }
    }

    pub(super) fn full_rule(&mut self, id: String, list: Option<Retained<WKContentRuleList>>, rules: usize, fresh: bool) {
        self.full_pending.push((id, list, rules));
        if self.full_pending.len() < self.full_expected {
            return;
        }
        let pending = std::mem::take(&mut self.full_pending);
        self.full_expected = 0;
        if pending.iter().any(|p| p.1.is_none()) {
            // A stored list is gone: make them again. One that does not
            // compile: keep what we have.
            return if fresh { self.lists_done(false) } else { self.look_at_lists() };
        }
        let old = blocker::active_ids(&self.data_dir);
        let ids: Vec<String> = pending.iter().map(|p| p.0.clone()).collect();
        let total: usize = pending.iter().map(|p| p.2).sum();
        self.full = pending.into_iter().filter_map(|p| p.1).collect();
        self.apply_rules();
        if fresh {
            blocker::set_active_ids(&self.data_dir, &ids);
            if let Some(store) = rule_store(self.mtm) {
                for stale in old.iter().filter(|o| !ids.contains(o)) {
                    // WebKit calls the handler without checking for one.
                    let done = RcBlock::new(|_: *mut NSError| {});
                    unsafe { store.removeContentRuleListForIdentifier_completionHandler(Some(&ns(stale)), Some(&done)) };
                }
            }
            self.lists_done(self.lists_complete);
            self.set_notice(&format!("filter lists ready: {total} rules"));
        } else {
            self.look_at_lists();
        }
    }

    /// Put the rule list on (or take it off) every open tab.
    pub(super) fn apply_rules(&mut self) {
        self.each_win(|a| a.apply_rules_here());
    }

    pub(super) fn apply_rules_here(&mut self) {
        // (Sleeping tabs get it when they wake.)
        for web in self.w.tabs.iter().filter_map(|t| t.web.as_ref()) {
            let controller = unsafe { web.configuration().userContentController() };
            unsafe {
                controller.removeAllContentRuleLists();
                for list in self.active_rules() {
                    controller.addContentRuleList(&list);
                }
            }
        }
    }
}
