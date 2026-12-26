//! Split view: two tabs side by side. One of them is the active tab, as ever;
//! the other is on screen too, and a click on its page makes it the active one.

use super::*;
use objc2_core_graphics::CGPath;
use objc2_quartz_core::CAShapeLayer;

/// Neither page gets narrower than this while the window has room for both.
const LEAST_W: f64 = 240.0;
/// How near the window's edge a dragged tab brings a floating sidebar back,
/// and how far past the sidebar it sends it away.
const EDGE: f64 = 12.0;

/// Two tabs shown side by side. In the list of tabs the right one always
/// comes straight after the left one (`tidy_splits`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Split {
    pub(super) left: u32,
    pub(super) right: u32,
    /// How much of the width the left one has.
    pub(super) share: f64,
}

impl Split {
    fn has(&self, id: u32) -> bool {
        self.left == id || self.right == id
    }
}

/// Which side of a split a tab is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Half {
    Left,
    Right,
}

/// The place that is free beside the page while a tab is held over it. It lies
/// under the pages, which make room for it.
pub(super) struct DropPlace {
    view: Retained<DimView>,
    line: Retained<CAShapeLayer>,
}

impl DropPlace {
    pub(super) fn new(mtm: MainThreadMarker, root: &NSView) -> Self {
        let view = DimView::new(mtm, Role::None, 0);
        set_radius(&view, PAGE_RADIUS);
        view.setHidden(true);
        let line = CAShapeLayer::new();
        line.setFillColor(None);
        line.setLineWidth(2.0);
        line.setLineDashPattern(Some(&NSArray::from_retained_slice(&[NSNumber::new_f64(7.0), NSNumber::new_f64(5.0)])));
        line.setContentsScale(2.0);
        if let Some(layer) = view.layer() {
            layer.addSublayer(&line);
        }
        root.addSubview(&view);
        Self { view, line }
    }

    /// Put it at `frame`, with its line around it.
    fn put(&self, frame: NSRect) {
        let size = frame.size;
        self.view.setFrame(frame);
        let (w, h) = ((size.width - 2.0).max(0.0), (size.height - 2.0).max(0.0));
        let r = PAGE_RADIUS.min(w / 2.0).min(h / 2.0);
        let around = unsafe { CGPath::with_rounded_rect(rect(1.0, 1.0, w, h), r, r, std::ptr::null()) };
        self.line.setPath(Some(&around));
    }
}

/// The two cards of a split in the room for one, with the margin between them.
fn halves(area: NSRect, share: f64) -> (NSRect, NSRect) {
    let room = (area.size.width - PAGE_GAP).max(0.0);
    let left = (room * fit(share, room)).round();
    let NSPoint { x, y } = area.origin;
    (rect(x, y, left, area.size.height), rect(x + left + PAGE_GAP, y, room - left, area.size.height))
}

/// Pages that were kept awake: those out of the window may sleep now.
pub(super) fn rest_now(pages: Vec<Retained<WKWebView>>) {
    for web in pages {
        let _: () = unsafe { msg_send![&*web, _endDeferringViewInWindowChanges] };
    }
}

/// The nearest share that leaves both sides wide enough.
fn fit(share: f64, room: f64) -> f64 {
    let least = (LEAST_W / room.max(1.0)).min(0.5);
    share.clamp(least, 1.0 - least)
}

impl App {
    /// The other tab of the split that tab `i` is in.
    pub(super) fn mate(&self, i: usize) -> Option<usize> {
        let id = self.w.tabs.get(i)?.id;
        let s = self.w.splits.iter().find(|s| s.has(id))?;
        self.index_of(if s.left == id { s.right } else { s.left })
    }

    pub(super) fn half(&self, i: usize) -> Option<Half> {
        let id = self.w.tabs.get(i)?.id;
        self.w.splits.iter().find(|s| s.has(id)).map(|s| if s.left == id { Half::Left } else { Half::Right })
    }

    /// The tab that stands for `i` when it is moved: of a split, the left one.
    pub(super) fn head(&self, i: usize) -> usize {
        self.mate(i).filter(|_| self.half(i) == Some(Half::Right)).unwrap_or(i)
    }

    /// The tabs on screen, from left to right: one, or the two of a split.
    pub(super) fn on_screen(&self) -> Vec<usize> {
        let i = self.w.active;
        if i >= self.w.tabs.len() {
            return Vec::new();
        }
        match (self.mate(i), self.half(i)) {
            (Some(mate), Some(Half::Left)) => vec![i, mate],
            (Some(mate), _) => vec![mate, i],
            _ => vec![i],
        }
    }

    /// The split on screen, if there is one.
    fn shown_split(&self) -> Option<Split> {
        let id = self.w.tabs.get(self.w.active)?.id;
        self.w.splits.iter().find(|s| s.has(id)).copied()
    }

    /// The cards the pages are in: a page alone and the left one of two are in
    /// the first.
    pub(super) fn cards(&self) -> [&NSView; 2] {
        [&self.w.content, &self.w.aside]
    }

    /// The card with the active tab's page.
    pub(super) fn active_card(&self) -> &NSView {
        self.cards()[usize::from(self.half(self.w.active) == Some(Half::Right))]
    }

    /// Splits hold together only what is in one place: a tab that went to
    /// another space, folder or window has left its split. What remains is put
    /// side by side in the list too.
    fn tidy_splits(&mut self) {
        if self.w.splits.is_empty() {
            return;
        }
        let mut splits = std::mem::take(&mut self.w.splits);
        splits.retain(|s| {
            let tab = |id| self.w.tabs.iter().find(|t| t.id == id);
            let (Some(a), Some(b)) = (tab(s.left), tab(s.right)) else { return false };
            // (The tour has the window to itself.)
            a.space == b.space && a.folder == b.folder && [a, b].iter().all(|t| t.internal != Some("welcome"))
        });
        for s in &splits {
            if let (Some(l), Some(r)) = (self.index_of(s.left), self.index_of(s.right))
                && r != l + 1 {
                    self.move_tab(r, if r < l { l } else { l + 1 });
                }
        }
        self.w.splits = splits;
    }

    /// Put the pages of the tabs on screen into their cards, and take all
    /// others out. True if there now are other cards than before, which then
    /// have to be laid out.
    pub(super) fn show_pages(&mut self) -> bool {
        self.tidy_splits();
        let shown = self.on_screen();
        if shown.is_empty() {
            return false;
        }
        // The page that was here stays under the one that takes its place.
        let content = &self.w.content;
        let here = |web: &WKWebView| unsafe { web.superview() }.is_some_and(|v| std::ptr::eq(&*v, &**content));
        let under = self.w.under.clone().filter(|old| shown.len() == 1 && here(old) && !self.w.tabs[shown[0]].holds(Retained::as_ptr(old) as usize));
        if under.is_none() && let Some(old) = self.w.under.take() {
            // (Of a closed tab nothing else would take it out.)
            self.take_out(&old);
        }
        if under.is_none() {
            self.drop_deep();
        }
        for (i, tab) in self.w.tabs.iter().enumerate() {
            // (Those in `leaving` go when the new ones have faded in.)
            let leaves = |w: &WKWebView| unsafe { w.superview() }.is_some_and(|v| self.w.leaving.contains(&v));
            if let Some(web) = tab.web.as_ref().filter(|w| !shown.contains(&i) && under.as_ref() != Some(*w) && !self.w.deep.contains(w) && !leaves(w)) {
                web.removeFromSuperview();
            }
        }
        let places = self.page_places();
        for (k, &i) in shown.iter().enumerate() {
            if let Some(url) = self.w.tabs[i].pending.take() {
                self.load(i, &url);
            }
            let web = self.wake(i);
            match (&under, self.w.deep.iter().position(|w| *w == web)) {
                // Back before it was covered.
                (Some(old), Some(at)) => {
                    self.w.deep.remove(at);
                    self.fade_back(old, &self.w.deep[at..], &web, self.w.tabs[i].clear);
                }
                // (Or before it had faded out: it would stay invisible.)
                _ => Self::fade_in_again(&web),
            }
            let [card, other] = if k == 0 { self.cards() } else { [self.cards()[1], self.cards()[0]] };
            // (A page showing a video full screen is elsewhere, and stays.)
            let at = unsafe { web.superview() };
            // (Or it had only just left.)
            if at.is_none_or(|v| std::ptr::eq(&*v, other) || self.w.leaving.contains(&v)) {
                // (Or it would fade in by itself, in the middle of a motion.)
                // It has the size its card is about to get: at that of the
                // pages before, it would be drawn wrong and then once more.
                let size = if k == 0 { places.0 } else { places.1.unwrap_or(places.0) }.size;
                let size = if size.width > 0.0 { size } else { card.bounds().size };
                still(|| {
                    web.setFrame(rect(0.0, 0.0, size.width, size.height));
                    card.addSubview(&web);
                });
                if let Some(old) = &under {
                    let tab = &self.w.tabs[i];
                    if tab.drawn || tab.clear {
                        self.fade_over(old, &web, tab.clear);
                    } else {
                        self.await_page(false);
                    }
                }
            }
        }
        let now = self.shown_split().map(|s| (s.left, s.right));
        std::mem::replace(&mut self.w.paired, now) != now
    }

    /// Where the card of the page on screen goes, and that of a second one.
    fn page_places(&self) -> (NSRect, Option<NSRect>) {
        let area = self.w.area;
        match (self.shown_split(), self.w.drop_side) {
            (Some(s), _) => {
                let (a, b) = halves(area, s.share);
                (a, Some(b))
            }
            // The page makes room for the tab held over it.
            (None, Some(right)) => {
                let (a, b) = halves(area, 0.5);
                (if right { a } else { b }, None)
            }
            (None, None) => (area, None),
        }
    }

    /// Part of every layout: the pages in their cards, which share `area`.
    pub(super) fn layout_pages(&mut self, area: NSRect) {
        self.w.area = area;
        self.show_pages();
        // Where a tab was just let go over the page. It made room for it
        // before that, so all is in its place already.
        let dropped = self.w.drop_at.take();
        let split = self.shown_split();
        let (first, second) = self.page_places();
        // (Each page is placed by itself, below.)
        let [content, aside] = self.cards();
        let place = |card: &NSView, frame: NSRect| {
            card.setAutoresizesSubviews(false);
            let from = if dropped.is_some() {
                jump(card, frame);
                frame
            } else {
                self.slide(card, frame)
            };
            card.setAutoresizesSubviews(true);
            from
        };
        let mut from = vec![place(content, first)];
        if let Some(frame) = second {
            if aside.isHidden() {
                // It appears where it stays, while the first makes room.
                still(|| {
                    place(aside, frame);
                    aside.setHidden(false);
                });
                if self.in_motion && dropped.is_none() {
                    Self::glide(aside, 0.0, true);
                }
                from.push(frame);
            } else {
                from.push(place(aside, frame));
            }
        }
        aside.setHidden(second.is_none());
        self.w.split_resize.setHidden(second.is_none());
        if let Some(f) = second {
            self.w.split_resize.setFrame(rect(f.origin.x - PAGE_GAP - 1.0, f.origin.y, PAGE_GAP + 2.0, f.size.height));
        }
        // Of two pages, the one the tab would take the place of steps back.
        for (card, right) in self.cards().into_iter().zip([false, true]) {
            let alpha = if split.is_some() && self.w.drop_side == Some(right) { 0.25 } else { 1.0 };
            // (While ink is painted there are no pages to see.)
            if card.alphaValue() != alpha && !self.painting_here() {
                if dropped.is_some() { still(|| card.setAlphaValue(alpha)) } else { card.setAlphaValue(alpha) }
            }
        }
        for ((&i, card), from) in self.on_screen().iter().zip(self.cards()).zip(from) {
            if let Some(web) = &self.w.tabs[i].web {
                self.settle_page(web, card, from);
            }
        }
        if let Some(at) = dropped {
            self.pour(self.active_card(), at);
        }
    }

    /// Of two pages, the one that is active has a line around it in its
    /// space's color.
    pub(super) fn mark_page(&self) {
        let split = self.shown_split().is_some();
        let active = self.active_card();
        for card in self.cards() {
            if split && std::ptr::eq(card, active) {
                let color = self.w.spaces.get(self.w.space).map_or(ACCENT, |s| s.color);
                set_border(card, &rgb(color, 1.0), 2.0);
            } else {
                set_border(card, &white(if self.is_clear(card) { 0.0 } else { 0.08 }), 1.0);
            }
        }
    }

    /// Whether another tab can be shown beside the active one.
    pub(super) fn can_split(&self) -> bool {
        self.w.tabs.get(self.w.active).is_some_and(|t| t.internal != Some("welcome")) && self.ink.is_none()
    }

    /// Show the tab `with` beside the tab `keep`, on its right or its left,
    /// and go there. It joins it in its space and folder.
    pub(super) fn join(&mut self, keep: u32, with: u32, right: bool) {
        let (Some(k), Some(w)) = (self.index_of(keep), self.index_of(with)) else { return };
        if keep == with || !self.can_split() {
            return;
        }
        self.w.splits.retain(|s| !s.has(keep) && !s.has(with));
        let (space, folder) = (self.w.tabs[k].space, self.w.tabs[k].folder);
        let tab = &mut self.w.tabs[w];
        if tab.space != space {
            (tab.space, tab.folder, tab.home, tab.home_title) = (space, None, None, None);
        }
        self.set_folder(w, folder);
        let (left, right) = if right { (keep, with) } else { (with, keep) };
        self.w.splits.push(Split { left, right, share: 0.5 });
        // The one that joins goes to the other in the list, not that to it.
        if left == with
            && let (Some(k), Some(w)) = (self.index_of(keep), self.index_of(with)) {
                self.move_tab(w, if w < k { k - 1 } else { k });
            }
        let Some(w) = self.index_of(with) else { return };
        self.animated(|a| a.activate(w));
        self.save_session();
    }

    /// Go back to one page. Both tabs stay.
    pub(super) fn unsplit(&mut self, i: usize) {
        let Some(id) = self.w.tabs.get(i).map(|t| t.id) else { return };
        self.w.splits.retain(|s| !s.has(id));
        self.animated(|a| a.layout());
        self.save_session();
    }

    /// Open a page beside the active one.
    pub(super) fn open_beside(&mut self, url: &str) {
        let Some(keep) = self.w.tabs.get(self.w.active).map(|t| t.id) else { return };
        let i = self.add_tab(Some(url), None, true);
        let id = self.w.tabs[i].id;
        self.join(keep, id, true);
        self.layout();
    }

    /// The gap between the two is dragged to `x`, or was (`done`).
    pub(super) fn drag_split(&mut self, x: f64, done: bool) {
        let Some(shown) = self.shown_split() else { return };
        let room = self.w.content.frame().size.width + self.w.aside.frame().size.width;
        let share = fit((x - PAGE_GAP / 2.0 - self.w.content.frame().origin.x) / room.max(1.0), room);
        for s in self.w.splits.iter_mut().filter(|s| **s == shown) {
            s.share = share;
        }
        self.layout();
        if done {
            self.save_session();
        }
    }

    /// The mouse went down at a point of this window: if that was on the other
    /// page of a split, that is the active one now, before it hears of it.
    pub(super) fn press_page(&mut self, at: NSPoint) {
        if self.shown_split().is_none() || self.w.palette.open {
            return;
        }
        let hit = unsafe { self.w.root.superview() }.and_then(|v| v.hitTest(at));
        let other = self.on_screen().into_iter().zip(self.cards()).find(|(i, card)| *i != self.w.active && hit.as_ref().is_some_and(|h| h.isDescendantOf(card))).map(|(i, _)| i);
        if let Some(i) = other {
            self.activate(i);
        }
    }

    /// Whether that is over the page, and not over a sidebar that slid out
    /// over it. (Tabs put in order there may stray a little over the page.)
    fn over_page(&self, at: NSPoint) -> bool {
        let area = self.w.area;
        let from = match self.floating_side() {
            Some(width) if self.w.peeking => width + 24.0,
            Some(_) => EDGE,
            None => area.origin.x + 24.0,
        };
        at.x > from && at.x < area.origin.x + area.size.width && at.y > area.origin.y + 12.0 && at.y < area.origin.y + area.size.height
    }

    /// The tab a dragged one would join when its own page is the one on
    /// screen, as it is once it was pressed: the one that was there before.
    fn beneath(&self, id: u32) -> Option<usize> {
        let held = self.index_of(id)?;
        let mate = self.mate(held).map(|m| self.w.tabs[m].id);
        let from = self.w.pressed_from;
        if mate.is_some() && (from == mate || from == Some(id)) {
            return None; // Half of the split that was there already.
        }
        let fits = |i: &usize| *i != held && Some(self.w.tabs[*i].id) != mate && self.w.tabs[*i].space == self.w.space && !self.w.tabs[*i].url.is_empty();
        let known = [from, self.w.before].into_iter().flatten().filter_map(|id| self.index_of(id)).find(fits);
        // (Or else the nearest one in the list.)
        known.or_else(|| self.visible().into_iter().filter(fits).min_by_key(|i| i.abs_diff(held)))
    }

    /// A tab was pressed, and may be dragged: the pages on screen stay awake
    /// until it is let go. Putting one back into the window makes Dim wait for
    /// it otherwise, with the tab stuck in the hand.
    pub(super) fn stay_awake(&mut self) {
        rest_now(std::mem::take(&mut self.w.awake));
        self.hold_shown();
    }

    fn hold_shown(&mut self) {
        for i in self.on_screen() {
            let Some(web) = self.w.tabs[i].web.clone().filter(|w| !self.w.awake.contains(w)) else { continue };
            if web.respondsToSelector(sel!(_beginDeferringViewInWindowChanges)) {
                let _: () = unsafe { msg_send![&*web, _beginDeferringViewInWindowChanges] };
                self.w.awake.push(web);
            }
        }
    }

    /// The tab is dragged now. If it goes over the page, its own makes way for
    /// another: that one is woken before, without waiting for it.
    pub(super) fn expect_page(&mut self, id: u32) {
        self.hold_shown();
        let Some(web) = self.beneath(id).and_then(|i| self.w.tabs[i].web.clone()) else { return };
        let out = unsafe { web.superview() }.is_none() && !self.w.awake.contains(&web);
        if !out || !web.respondsToSelector(sel!(_prepareForMoveToWindow:completionHandler:)) {
            return;
        }
        let (window, ptr) = (self.w.id, Retained::as_ptr(&web) as usize);
        let ready = RcBlock::new(move || dispatch_to(Some(window), Event::PageReady(ptr)));
        let _: () = unsafe { msg_send![&*web, _prepareForMoveToWindow: &*self.w.window, completionHandler: &*ready] };
    }

    /// It is awake: it waits under the page of the dragged tab. (Also if that
    /// was let go by now: WebKit counts on it coming, and then it goes.)
    pub(super) fn page_ready(&mut self, web: usize) {
        let Some(web) = self.index_of_web(web).and_then(|i| self.w.tabs[i].web.clone()).filter(|w| unsafe { w.superview() }.is_none()) else { return };
        let content = &self.w.content;
        still(|| {
            web.setFrame(content.bounds());
            content.addSubview_positioned_relativeTo(&web, NSWindowOrderingMode::Below, None);
        });
        if self.w.dragging && self.on_screen().len() == 1 && self.w.under.is_none() {
            self.w.under = Some(web);
        } else {
            self.take_out(&web);
        }
    }

    /// How wide the sidebar is, if it is one that floats over the page.
    fn floating_side(&self) -> Option<f64> {
        (self.config.vertical_tabs && !self.config.sidebar_visible).then(|| self.w.sidebar.frame().size.width)
    }

    /// A tab is dragged to `at`, or let go there. A floating sidebar would be
    /// in the way of the page: it goes once the tab is past it, and comes back
    /// at the window's edge. (The mouse does not say that it left while its
    /// button is down.) True if there is no list to drag the tab in.
    pub(super) fn side_makes_way(&mut self, at: NSPoint, done: bool) -> bool {
        let Some(width) = self.floating_side() else { return false };
        let area = self.w.area;
        let beside = at.y >= area.origin.y && at.y <= area.origin.y + area.size.height;
        let open = match (self.w.peeking, done) {
            (true, false) => at.x <= width + EDGE,
            (true, true) => beside && at.x >= 0.0 && at.x <= width + EDGE,
            (false, false) => beside && at.x >= 0.0 && at.x <= EDGE,
            (false, true) => false,
        };
        if self.w.peeking != open {
            self.w.peeking = open;
            self.animated(|a| a.layout());
        }
        !open
    }

    /// Where a tab dragged to `at` would go on the page: to its right or its
    /// left, and which part of the window that is.
    fn split_target(&self, id: u32, at: NSPoint) -> Option<(bool, NSRect)> {
        if !self.can_split() || self.on_screen().iter().any(|&i| self.w.tabs[i].id == id) {
            return None;
        }
        let (left, right) = halves(self.w.area, self.shown_split().map_or(0.5, |s| s.share));
        let on_right = at.x > right.origin.x - PAGE_GAP / 2.0;
        Some((on_right, if on_right { right } else { left }))
    }

    /// A tab is held over the window at `at` (none: not over the page). The
    /// page makes room for it where it would go. True if there is such a place.
    pub(super) fn offer_split(&mut self, id: u32, at: Option<NSPoint>) -> bool {
        let at = at.filter(|at| self.over_page(*at));
        if at.is_none() {
            self.put_back();
        } else if self.can_split() && self.on_screen().iter().any(|&i| self.w.tabs[i].id == id)
            && let Some(under) = self.beneath(id) {
                self.w.lifted = Some(id);
                self.activate(under);
            }
        let target = at.and_then(|at| self.split_target(id, at));
        let side = target.map(|t| t.0);
        if side != self.w.drop_side {
            self.w.drop_side = side;
            match target {
                Some((_, frame)) => {
                    self.show_place(frame);
                    self.tap(NSHapticFeedbackPattern::Alignment);
                }
                None => self.w.drop_place.view.setHidden(true),
            }
            self.animated(|a| a.layout());
        }
        side.is_some()
    }

    fn show_place(&self, frame: NSRect) {
        let p = &self.w.drop_place;
        let color = self.w.spaces.get(self.w.space).map_or(ACCENT, |s| s.color);
        set_bg(&p.view, &rgb(color, 0.14));
        p.line.setStrokeColor(Some(&rgb(color, 0.8).CGColor()));
        p.put(frame);
        p.view.setHidden(false);
        if self.motion() {
            Self::glide(&p.view, 0.0, true);
        }
    }

    /// The page has filled the place it was dropped in.
    pub(super) fn poured(&self) {
        if self.w.drop_side.is_none() {
            self.w.drop_place.view.setHidden(true);
        }
    }

    /// A tab whose page made way while it was dragged is the active one again.
    fn put_back(&mut self) {
        if let Some(i) = self.w.lifted.take().and_then(|id| self.index_of(id)).filter(|&i| self.w.tabs[i].space == self.w.space) {
            self.hold_shown();
            self.activate(i);
        }
    }

    /// It was let go at a point of the window. True if that was over the page:
    /// it is beside it now.
    pub(super) fn drop_split(&mut self, id: u32, at: NSPoint) -> bool {
        let Some(right) = self.w.drop_side.take() else {
            self.put_back();
            return false;
        };
        self.w.lifted = None;
        // In a split it takes the place of the page it was dropped on.
        let shown = self.on_screen();
        let keep = if right { shown.first() } else { shown.last() }.map(|&i| self.w.tabs[i].id);
        if let Some(keep) = keep {
            self.w.drop_at = Some(at);
            self.join(keep, id, right);
            // In the list it is where it belongs at once: it was not there to
            // be seen on its way.
            if let Some(pill) = self.index_of(id).map(|i| &self.w.tabs[i].view.pill).filter(|_| self.motion()) {
                rest(pill);
                Self::glide(pill, 0.0, true);
            }
        }
        if self.w.drop_at.take().is_some() {
            // It could not be, after all.
            self.poured();
            self.layout();
        }
        true
    }

    /// Move the active tab one place to the left or right among its
    /// neighbours. In a split it first changes sides; then both move.
    pub(super) fn move_active(&mut self, left: bool) {
        let i = self.w.active;
        let toward = if left { Half::Right } else { Half::Left };
        if self.half(i) == Some(toward) {
            let id = self.w.tabs[i].id;
            for s in self.w.splits.iter_mut().filter(|s| s.has(id)) {
                *s = Split { left: s.right, right: s.left, share: 1.0 - s.share };
            }
        } else {
            let Some(other) = swap_with(&self.visible(), i, left, |t| self.w.tabs[t].folder) else { return };
            let (mine, other) = (self.head(i), self.head(other));
            // (Their right halves follow, in `tidy_splits`.)
            if left { self.move_tab(mine, other) } else { self.move_tab(other, mine) }
        }
        self.layout();
        self.save_session();
    }

    /// For tests: what is wrong with the splits, if anything.
    pub(super) fn split_faults(&self) -> Vec<String> {
        let mut out = Vec::new();
        for s in &self.w.splits {
            let at = (self.index_of(s.left), self.index_of(s.right));
            if !matches!(at, (Some(l), Some(r)) if r == l + 1) {
                out.push(format!("split of tabs {at:?}"));
            }
        }
        let shown = self.shown_split().is_some();
        if self.w.aside.isHidden() == shown || self.w.split_resize.isHidden() == shown {
            out.push(format!("second card hidden {}, split {shown}", self.w.aside.isHidden()));
        }
        if !self.w.drop_place.view.isHidden() || self.w.drop_side.is_some() {
            out.push("a place offered to a tab that is not dragged".into());
        }
        // Nothing is left of a motion that is over.
        let pages = self.w.content.subviews().iter().filter(|v| v.downcast_ref::<WKWebView>().is_some()).count();
        if pages > 1 || self.w.under.is_some() {
            out.push(format!("{pages} pages in one card"));
        }
        for (k, card) in self.cards().iter().enumerate() {
            // (An open panel takes its place out of the page.)
            let cut = self.w.drawer.open().is_none() && card.layer().is_some_and(|l| l.mask().is_some());
            // (Painting ink hides them.)
            if card.alphaValue() != 1.0 && !self.painting_here() || cut {
                out.push(format!("card {k} at {:.2}, cut {cut}", card.alphaValue()));
            }
        }
        if !self.w.palette.open && !self.w.palette.scrim.isHidden() {
            out.push("a closed palette on screen".into());
        }
        if shown {
            let (a, b) = (self.w.content.frame(), self.w.aside.frame());
            if (a.origin.x + a.size.width + PAGE_GAP - b.origin.x).abs() > 1.0 || a.size.height != b.size.height {
                out.push("the two cards do not line up".into());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_cards_share_the_room_of_one() {
        let area = rect(280.0, 32.0, 1000.0, 700.0);
        let (a, b) = halves(area, 0.5);
        assert_eq!((a.origin.x, a.size.width, b.size.width), (280.0, 496.0, 496.0));
        assert_eq!(a.origin.x + a.size.width + PAGE_GAP, b.origin.x);
        assert_eq!(b.origin.x + b.size.width, 1280.0);
        // Neither gets too narrow, and in a narrow window both are the same.
        assert_eq!(halves(area, 0.01).0.size.width, LEAST_W);
        assert_eq!(halves(area, 0.99).1.size.width, LEAST_W);
        let (a, b) = halves(rect(0.0, 0.0, 308.0, 100.0), 0.9);
        assert_eq!((a.size.width, b.size.width), (150.0, 150.0));
        assert_eq!(halves(rect(0.0, 0.0, 0.0, 0.0), 0.3).0.size.width, 0.0);
    }
}
