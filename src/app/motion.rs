//! Animation, trackpad taps, and mouse-wheel events on their way to `glide`.

use super::*;

/// How long every animation in Dim takes, in seconds. Short on purpose:
/// enough to show what moved, not enough to wait for.
pub(super) const MOTION: f64 = 0.16;

/// Every scroll in Dim's windows passes here first. True if it was used up,
/// and nobody else should see it.
///
/// ⌘ + a two-finger horizontal swipe switches spaces from anywhere in the
/// window, not just over the top bar. The swipe is taken away from the page
/// so it does not also scroll or go back.
pub(super) fn wheel_event(ev: &NSEvent, window: Option<&NSWindow>) -> bool {
    if !ev.modifierFlags().contains(NSEventModifierFlags::Command) {
        return glide_wheel(ev, window);
    }
    let (dx, dy) = (ev.scrollingDeltaX(), ev.scrollingDeltaY());
    let window = window.map_or(0, |w| w.windowNumber());
    // A mouse wheel has no gesture phases, and usually only turns up and
    // down: ⌘ + wheel steps through the spaces. Windows with nowhere to go
    // keep their event.
    if ev.phase().is_empty() && ev.momentumPhase().is_empty() {
        if !with_app(|app| app.has_spaces(window)).unwrap_or(false) {
            return false;
        }
        let dx = wheel_step(dx, dy, ev.hasPreciseScrollingDeltas());
        dispatch_to(Some(window), Event::Scroll { dx, began: false, gesture: false, momentum: false });
        return true;
    }
    let began = ev.phase().contains(NSEventPhase::Began);
    if !began && dx.abs() < dy.abs() {
        return false;
    }
    dispatch_to(Some(window), Event::Scroll { dx, began, gesture: !ev.phase().is_empty(), momentum: !ev.momentumPhase().is_empty() });
    // Keep the very first event flowing (it carries no movement); the
    // sideways ones stop here.
    dx.abs() > 0.0 && dx.abs() >= dy.abs()
}

/// Smooth out a plain mouse wheel over a page. False if the event is anything
/// else (a trackpad, a smooth wheel, our own lists, ⌃ + wheel), the page wants
/// it whole, or animations are off, and should go on as it is.
fn glide_wheel(ev: &NSEvent, window: Option<&NSWindow>) -> bool {
    let plain = ev.phase().is_empty() && ev.momentumPhase().is_empty() && !ev.hasPreciseScrollingDeltas();
    let (dx, dy) = (ev.scrollingDeltaX(), ev.scrollingDeltaY());
    if !plain || (dx == 0.0 && dy == 0.0) || ev.modifierFlags().contains(NSEventModifierFlags::Control) {
        return false;
    }
    let at = ev.locationInWindow();
    let mut view = window.and_then(|w| w.contentView()).and_then(|c| unsafe { c.superview() }).and_then(|t| t.hitTest(at));
    while let Some(v) = view {
        match v.downcast::<WKWebView>() {
            Ok(web) => return with_app(|app| app.motion()).unwrap_or(false) && glide::wheel(&web, dx, dy, at, ev.modifierFlags()),
            Err(v) => view = unsafe { v.superview() },
        }
    }
    false
}

/// How far a mouse wheel moved, along whichever axis it moved most. A slow
/// notch on a plain wheel reports as little as 0.1 lines but is still a whole
/// step; smooth wheels report points, where that little is just jitter.
pub(super) fn wheel_step(dx: f64, dy: f64, precise: bool) -> f64 {
    let d = if dx.abs() > dy.abs() { dx } else { dy };
    if precise || d == 0.0 { d } else { d.signum() * d.abs().max(1.0) }
}

/// How long the page before stays, at most, for a new one to have something to
/// show. Longer than that, what is seen would not be the tab that is lit up.
const WAIT: f64 = 0.3;

/// See `Win::awaited`.
pub(super) struct Awaited {
    web: usize,
    /// Dim's own page takes the place of another in it. (One in a new tab is
    /// not waited for.)
    pub(super) late: bool,
    /// It takes the place of two, or one in another card (`leaving`), not of
    /// the one under it: its whole card stays unseen.
    pub(super) card: bool,
}

/// How long a page that nothing comes for stays unseen in its card, at most.
const BLANK: f64 = 20.0;

/// How many pages may show through at most, however fast one goes from one to
/// the next.
const DEEP: usize = 3;

/// How much later than asked for a fade may be over, at most.
const LATE: f64 = 0.5;

/// How long to wait at most for a page to draw itself at a new size.
const HOLD: f64 = 0.6;

/// Have all that `f` changes go to the screen at once. By itself each `still`
/// and each group of animations would go there as soon as it ends, and a frame
/// could come between a page and its fading in. (Nothing in it may open a menu
/// or a panel: the screen would stand still for as long.)
pub(super) fn together<R>(f: impl FnOnce() -> R) -> R {
    use objc2_quartz_core::CATransaction;
    CATransaction::begin();
    let out = f();
    CATransaction::commit();
    out
}

/// Do something without animating it, in the middle of what is.
pub(super) fn still(f: impl FnOnce()) {
    NSAnimationContext::beginGrouping();
    let ctx = NSAnimationContext::currentContext();
    ctx.setDuration(0.0);
    ctx.setAllowsImplicitAnimation(false);
    objc2_quartz_core::CATransaction::begin();
    objc2_quartz_core::CATransaction::setDisableActions(true);
    f();
    objc2_quartz_core::CATransaction::commit();
    NSAnimationContext::endGrouping();
}

/// Put a view at `frame` at once, also when it was on its way elsewhere.
pub(super) fn jump(view: &NSView, frame: NSRect) {
    still(|| view.setFrame(frame));
    if let Some(layer) = view.layer() {
        for path in ["position.x", "position.y", "bounds.size.width", "bounds.size.height"] {
            layer.removeAnimationForKey(&ns(path));
        }
    }
}

/// Have a view and all in it where they belong, without the way there.
pub(super) fn rest(view: &NSView) {
    if let Some(layer) = view.layer() {
        layer.removeAllAnimations();
    }
    view.subviews().iter().for_each(|v| rest(&v));
}

/// How much of a view is seen at present, if it is on its way in or out.
fn seen(view: &NSView) -> f64 {
    view.layer().map_or(1.0, |l| unsafe { l.presentationLayer() }.unwrap_or(l).opacity() as f64)
}

/// How far aside it is seen.
pub(super) fn aside(view: &NSView) -> f64 {
    let shown = view.layer().and_then(|l| unsafe { l.presentationLayer() });
    shown.and_then(|l| l.valueForKeyPath(ns_string!("transform.translation.x"))).and_then(|v| v.downcast::<NSNumber>().ok()).map_or(0.0, |n| n.as_f64())
}

/// Is it still fading in?
fn comes_in(view: &NSView) -> bool {
    view.layer().is_some_and(|l| unsafe { l.animationForKey(ns_string!("dim-opacity")) }.is_some())
}

/// Is all of it there, so that nothing shows through?
fn covers(view: &NSView) -> bool {
    !comes_in(view) && view.layer().is_some_and(|l| unsafe { l.animationForKey(ns_string!("dim-out")) }.is_none())
}

/// A page that fades out over the one that comes back.
fn in_front(view: &NSView) -> bool {
    view.layer().is_some_and(|l| unsafe { l.animationForKey(ns_string!("dim-front")) }.is_some())
}

/// Have an animation hold from the very first frame. One that is drawn a moment
/// before the animation's start would show where it ends: a page that fades in
/// would be all there, for that one frame.
pub(super) fn from_the_start(anim: &objc2_quartz_core::CAAnimation) {
    anim.setFillMode(unsafe { objc2_quartz_core::kCAFillModeBackwards });
}

/// Dim's one duration and curve, for a number of a layer's.
pub(super) fn ease(path: &str, from: f64, to: f64) -> Retained<objc2_quartz_core::CABasicAnimation> {
    let anim = objc2_quartz_core::CABasicAnimation::animationWithKeyPath(Some(&ns(path)));
    unsafe {
        anim.setFromValue(Some(&NSNumber::new_f64(from)));
        anim.setToValue(Some(&NSNumber::new_f64(to)));
    }
    from_the_start(&anim);
    anim.setDuration(MOTION);
    anim.setTimingFunction(Some(&objc2_quartz_core::CAMediaTimingFunction::functionWithName(unsafe { objc2_quartz_core::kCAMediaTimingFunctionEaseOut })));
    anim
}

/// For tests: turn a plain mouse wheel (in lines) at a point of the window,
/// from where a real one comes in.
pub(super) fn turn_wheel(window: &NSWindow, dx: f64, dy: f64, at: NSPoint, flags: NSEventModifierFlags) {
    let Some(ev) = glide::event(objc2_core_graphics::CGScrollEventUnit::Line, dx, dy, at, flags) else { return };
    if !wheel_event(&ev, Some(window))
        && let Some(view) = window.contentView().and_then(|c| unsafe { c.superview() }).and_then(|t| t.hitTest(at)) {
            view.scrollWheel(&ev);
        }
}

impl App {
    /// Animations are on unless the user or the system says otherwise.
    /// Tests run without them so that what they read has settled
    /// (`DIM_MOTION=1` turns them on there).
    pub(super) fn motion(&self) -> bool {
        if self.test && std::env::var_os("DIM_MOTION").is_none() {
            return false;
        }
        self.config.motion && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }

    /// Run `f` with its layout changes animated: one duration and one
    /// ease-out curve everywhere, so everything moves the same way.
    pub(super) fn animated(&mut self, f: impl FnOnce(&mut App)) {
        if !self.motion() || self.in_motion {
            return f(self);
        }
        NSAnimationContext::beginGrouping();
        let ctx = NSAnimationContext::currentContext();
        ctx.setDuration(MOTION);
        ctx.setAllowsImplicitAnimation(true);
        ctx.setTimingFunction(Some(&objc2_quartz_core::CAMediaTimingFunction::functionWithName(unsafe { objc2_quartz_core::kCAMediaTimingFunctionEaseOut })));
        self.in_motion = true;
        together(|| f(self));
        self.in_motion = false;
        NSAnimationContext::endGrouping();
    }

    /// Put `view` at `frame`. In motion it gets there from where it is now
    /// seen, moved by the display itself, however busy Dim or a page is.
    /// Returns where that is from.
    pub(super) fn slide(&self, view: &NSView, frame: NSRect) -> NSRect {
        let Some(layer) = view.layer().filter(|_| self.in_motion) else {
            view.setFrame(frame);
            return frame;
        };
        let seen = |l: &objc2_quartz_core::CALayer| (l.position(), l.bounds().size);
        let now = match unsafe { layer.presentationLayer() } {
            Some(shown) if !view.isHidden() => seen(&shown),
            _ => seen(&layer),
        };
        let was = view.frame();
        let model = layer.position();
        still(|| view.setFrame(frame));
        let to = seen(&layer);
        for (path, from, to) in [
            ("position.x", now.0.x, to.0.x),
            ("position.y", now.0.y, to.0.y),
            ("bounds.size.width", now.1.width, to.1.width),
            ("bounds.size.height", now.1.height, to.1.height),
        ] {
            if from == to {
                layer.removeAnimationForKey(&ns(path));
            } else {
                layer.addAnimation_forKey(&ease(path, from, to), Some(&ns(path)));
            }
        }
        rect(was.origin.x + now.0.x - model.x, was.origin.y + now.0.y - model.y, now.1.width, now.1.height)
    }

    /// Slide a view as wide as `w` in from the window's left edge, or out past
    /// it (`shown`; none: it is hidden). It is in its place all the time.
    /// `fresh`: it was hidden until now.
    pub(super) fn slide_aside(&self, view: &NSView, w: f64, fresh: bool, shown: Option<bool>) {
        let Some(layer) = view.layer() else { return };
        let path = "transform.translation.x";
        let (out, back) = (ns_string!("dim-aside"), ns_string!("dim-back"));
        let leaves = unsafe { layer.animationForKey(out) }.is_some();
        // (From where it is seen, if it was on its way.)
        let now = || unsafe { layer.presentationLayer() }.and_then(|l| l.valueForKeyPath(&ns(path))).and_then(|v| v.downcast::<NSNumber>().ok()).map_or(0.0, |n| n.as_f64());
        match shown {
            Some(true) if fresh || leaves => {
                let from = if fresh { self.w.changed.as_ref().map_or(0.0, |c| c.from) - w } else { now() };
                layer.removeAnimationForKey(out);
                if self.in_motion {
                    layer.addAnimation_forKey(&ease(path, from, 0.0), Some(back));
                }
            }
            Some(false) if !leaves => {
                let away = ease(path, now(), -w);
                away.setFillMode(unsafe { objc2_quartz_core::kCAFillModeBoth });
                away.setRemovedOnCompletion(false);
                layer.removeAnimationForKey(back);
                layer.addAnimation_forKey(&away, Some(out));
            }
            None => {
                layer.removeAnimationForKey(out);
                layer.removeAnimationForKey(back);
            }
            _ => {}
        }
    }

    /// Give the page its new size while the card around it slides there from
    /// `from`. It is laid out once, not at every step, and stands still on
    /// screen: a page that takes its time would otherwise be carried along by
    /// the card's edge and catch up later.
    pub(super) fn settle_page(&self, web: &WKWebView, card: &NSView, from: NSRect) {
        let (to, size) = (card.frame(), card.bounds());
        let (dx, dy) = (to.origin.x - from.origin.x, to.origin.y - from.origin.y);
        if !self.in_motion || from.size.width == to.size.width && dy == 0.0 {
            steady::stands(web, size.size.width, to.origin.x);
            return web.setFrame(size);
        }
        still(|| web.setFrame(size));
        let Some(layer) = web.layer() else { return };
        // (The card's top moves when tabs go to the top bar or leave it. A
        // layer's y runs up, and the page hangs from the card's foot.)
        for (path, d, key) in [("transform.translation.x", dx, ns_string!("dim-still")), ("transform.translation.y", dy, ns_string!("dim-still-y"))] {
            if d != 0.0 {
                let along = ease(path, d, 0.0);
                along.setAdditive(true);
                layer.addAnimation_forKey(&along, Some(key));
            }
        }
        if !self.is_clear(card) {
            self.fill_card(web, card);
        }
        // Until the page is drawn at the new size, its old drawing stays
        // where it was.
        if steady::moves(web, size.size.width, to.origin.x, from.origin.x) {
            return;
        }
        // (Not public; without it that jumps for a moment.)
        if !web.respondsToSelector(sel!(_doAfterNextPresentationUpdate:)) {
            return;
        }
        let hold = ease("transform.translation.x", -dx, -dx);
        hold.setAdditive(true);
        hold.setDuration(HOLD);
        let key = ns_string!("dim-hold");
        layer.addAnimation_forKey(&hold, Some(key));
        let done = RcBlock::new(move || layer.removeAnimationForKey(key));
        let _: () = unsafe { msg_send![web, _doAfterNextPresentationUpdate: &*done] };
    }

    /// Where a page does not reach yet, its card has the page's color.
    fn fill_card(&self, web: &WKWebView, card: &NSView) {
        if let Some(card) = card.layer() {
            let color = unsafe { web.underPageBackgroundColor() }.CGColor();
            let color: &AnyObject = (*color).as_ref();
            let fill = objc2_quartz_core::CABasicAnimation::animationWithKeyPath(Some(ns_string!("backgroundColor")));
            unsafe {
                fill.setFromValue(Some(color));
                fill.setToValue(Some(color));
            }
            from_the_start(&fill);
            fill.setDuration(HOLD);
            card.addAnimation_forKey(&fill, Some(ns_string!("dim-fill")));
        }
    }

    /// Bring a view in from `dx` points to the side of where it now is,
    /// optionally fading up from clear. The view is already in its final
    /// place; only what is drawn moves.
    pub(super) fn glide(view: &NSView, dx: f64, fade: bool) {
        let Some(layer) = view.layer() else { return };
        let mut moves: Vec<(&str, f64, f64)> = Vec::new();
        if dx != 0.0 {
            moves.push(("transform.translation.x", dx, 0.0));
        }
        if fade {
            moves.push(("opacity", 0.0, 1.0));
        }
        for (path, from, to) in moves {
            layer.addAnimation_forKey(&ease(path, from, to), Some(&ns(&format!("dim-{path}"))));
        }
    }

    /// The same from below or above too, over what it passes.
    pub(super) fn fly(view: &NSView, dx: f64, dy: f64) {
        let Some(layer) = view.layer() else { return };
        for (path, from, to) in [("transform.translation.x", dx, 0.0), ("transform.translation.y", dy, 0.0), ("zPosition", 1.0, 1.0)] {
            layer.addAnimation_forKey(&ease(path, from, to), Some(&ns(&format!("dim-{path}"))));
        }
    }

    /// Fade a page in over the one it takes the place of, which goes once that
    /// is covered. The new one is on top from the start, so clicks and
    /// scrolling are its own at once.
    pub(super) fn fade_over(&self, old: &WKWebView, new: &WKWebView, clear: bool) {
        use objc2_quartz_core::CATransaction;
        let (id, ptr) = (self.w.id, old as *const WKWebView as usize);
        let done = RcBlock::new(move || dispatch_to(Some(id), Event::PageGone(ptr)));
        CATransaction::begin();
        unsafe { CATransaction::setCompletionBlock(Some(&done)) };
        Self::glide(new, 0.0, true);
        // Through a see-through page it would show until the end.
        if clear {
            self.w.deep.iter().for_each(|page| Self::fade_out(page));
            Self::fade_out(old);
        }
        CATransaction::commit();
    }

    /// `new` comes back before `old`, or those `between` the two, had taken its
    /// place: what is seen of them goes the other way from here.
    pub(super) fn fade_back(&self, old: &WKWebView, between: &[Retained<WKWebView>], new: &WKWebView, clear: bool) {
        use objc2_quartz_core::CATransaction;
        let Some(under) = new.layer() else { return };
        let (id, ptr) = (self.w.id, old as *const WKWebView as usize);
        let done = RcBlock::new(move || dispatch_to(Some(id), Event::PageGone(ptr)));
        let from = seen(new);
        let again = in_front(new);
        // (On top for clicks, whatever is seen over it.)
        still(|| self.w.content.addSubview_positioned_relativeTo(new, NSWindowOrderingMode::Above, Some(old)));
        CATransaction::begin();
        unsafe { CATransaction::setCompletionBlock(Some(&done)) };
        if !again {
            let front = ease("zPosition", 1.0, 1.0);
            front.setDuration(MOTION * 2.0);
            for page in between.iter().map(|p| &**p).chain([old]) {
                Self::fade_out(page);
                if let Some(layer) = page.layer() {
                    layer.addAnimation_forKey(&front, Some(ns_string!("dim-front")));
                }
            }
        } else if clear {
            Self::fade_out(old);
        }
        under.removeAnimationForKey(ns_string!("dim-front"));
        under.removeAnimationForKey(ns_string!("dim-out"));
        if from < 1.0 {
            under.addAnimation_forKey(&ease("opacity", from, 1.0), Some(ns_string!("dim-opacity")));
        }
        CATransaction::commit();
    }

    /// Take out the pages that were under the one before.
    pub(super) fn drop_deep(&mut self) {
        for page in std::mem::take(&mut self.w.deep) {
            Self::fade_in_again(&page);
            self.take_out(&page);
        }
    }

    /// Does something still show through the page on screen, or over it?
    fn halfway(&self) -> bool {
        self.motion() && self.w.under.as_ref().is_some_and(|old| in_front(old) || self.page().is_some_and(|web| seen(web) < 0.999))
    }

    /// Keep the page on screen unseen until there is something in it: a light
    /// page would come after a dark flash.
    pub(super) fn await_page(&mut self, late: bool) {
        let Some(web) = self.page().cloned().filter(|_| self.motion() && self.w.window.isVisible()) else { return };
        // (Over two pages its card is another than theirs, and stays unseen too.)
        let card = self.w.under.is_none() && !self.w.leaving.is_empty();
        let seen_in: &NSView = if card { &self.w.content } else { &web };
        let Some(layer) = seen_in.layer() else { return };
        let ptr = Retained::as_ptr(&web) as usize;
        self.w.awaited = Some(Awaited { web: ptr, late, card });
        // (Another animation takes its place, or it runs out by itself.)
        let unseen = ease("opacity", 0.0, 0.0);
        unseen.setDuration(WAIT * 2.0);
        layer.addAnimation_forKey(&unseen, Some(ns_string!("dim-opacity")));
        let when = dispatch2::DispatchTime::NOW.time((WAIT * 1e9) as i64);
        let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch(Event::NotDrawn(ptr)));
    }

    /// There is something to see in a page now (`really`), or it is not waited
    /// for any longer.
    pub(super) fn drawn(&mut self, web: usize, really: bool) {
        together(|| self.drawn_now(web, really));
    }

    fn drawn_now(&mut self, web: usize, really: bool) {
        if let Some(i) = self.index_of_web(web).filter(|_| really) {
            self.w.tabs[i].drawn = true;
        }
        if let Some(a) = self.w.awaited.take_if(|a| a.web == web) {
            if !really {
                self.blank(self.w.active);
            }
            self.reveal(&a);
            self.refresh();
        } else if let Some(i) = self.index_of_web(web).filter(|_| really) {
            self.fill_blank(i);
        }
    }

    /// A page on screen takes long. Its card is seen without it, and it fades
    /// in once there is something in it: it would be there at a blow.
    fn blank(&self, i: usize) {
        let tab = &self.w.tabs[i];
        // (One that another page writes in goes nowhere, and does not tell.)
        let Some(web) = tab.web.as_ref().filter(|web| !tab.drawn && !tab.clear && unsafe { web.URL() }.and_then(|u| u.absoluteString()).is_some_and(|u| u.to_string() != "about:blank")) else { return };
        let Some(host) = steady::host(web) else { return };
        let unseen = ease("opacity", 0.0, 0.0);
        unseen.setDuration(BLANK);
        host.addAnimation_forKey(&unseen, Some(ns_string!("dim-blank")));
    }

    /// (WebKit draws nothing of a page before it says so, or until it has all.)
    pub(super) fn fill_blank(&self, i: usize) {
        let key = ns_string!("dim-blank");
        let Some(host) = self.w.tabs[i].web.as_ref().and_then(|web| steady::host(web)) else { return };
        if unsafe { host.animationForKey(key) }.is_some() {
            host.removeAnimationForKey(key);
            host.addAnimation_forKey(&ease("opacity", 0.0, 1.0), Some(ns_string!("dim-fills")));
        }
    }

    /// Fade in the page that was waited for.
    pub(super) fn reveal(&mut self, was: &Awaited) {
        if was.card {
            return self.fade_cards(0.0);
        }
        let Some(web) = self.page() else { return };
        match &self.w.under {
            Some(old) => self.fade_over(old, web, self.w.tabs[self.w.active].clear || !self.w.tabs[self.w.active].drawn),
            None => Self::glide(web, 0.0, true),
        }
    }

    /// The page on screen makes way: nothing waits for it any longer. True if
    /// something did.
    fn stop_waiting(&mut self) -> bool {
        if self.w.awaited.take().is_none() {
            return false;
        }
        for layer in [self.page().and_then(|web| web.layer()), self.w.content.layer()].into_iter().flatten() {
            layer.removeAnimationForKey(ns_string!("dim-opacity"));
        }
        true
    }

    /// Until it is taken away.
    pub(super) fn fade_out(view: &NSView) {
        let Some(layer) = view.layer() else { return };
        // (From where it is, if it was still coming.)
        let now = seen(view);
        let out = ease("opacity", now, 0.0);
        out.setFillMode(unsafe { objc2_quartz_core::kCAFillModeBoth });
        out.setRemovedOnCompletion(false);
        layer.removeAnimationForKey(ns_string!("dim-opacity"));
        layer.addAnimation_forKey(&out, Some(ns_string!("dim-out")));
    }

    /// Undo `fade_out`.
    pub(super) fn fade_in_again(view: &NSView) {
        if let Some(layer) = view.layer() {
            layer.removeAnimationForKey(ns_string!("dim-out"));
            layer.removeAnimationForKey(ns_string!("dim-front"));
        }
    }

    /// Something fades in over what was there, which `fades_done` clears away
    /// afterwards, as part of a layout.
    pub(super) fn start_fade(&mut self) {
        self.fade_for(MOTION);
    }

    fn fade_for(&mut self, secs: f64) {
        self.w.fades = Some(Instant::now() + Duration::from_secs_f64(secs));
        let id = self.w.id;
        let when = dispatch2::DispatchTime::NOW.time((secs * 1.1e9) as i64);
        let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch_to(Some(id), Event::Layout));
    }

    pub(super) fn fades_done(&mut self) {
        if !self.w.awaited.as_ref().is_some_and(|a| a.card) && self.w.fades.is_none_or(|t| Instant::now() >= t) {
            self.drop_leaving();
        }
    }

    /// (The page too: it may be about to come back into its card.)
    fn drop_leaving(&mut self) {
        for place in self.w.leaving.drain(..) {
            place.subviews().iter().for_each(|page| page.removeFromSuperview());
            place.removeFromSuperview();
        }
    }

    /// Fade in the pages that take the place of those in `leave_pages`, from
    /// `dx` to the side.
    pub(super) fn bring_pages(&mut self, dx: f64) {
        if !self.motion() {
            return;
        }
        let shown = self.on_screen();
        if let [i] = shown[..]
            && dx == 0.0 && !self.w.leaving.is_empty() && !self.w.tabs[i].drawn && !self.w.tabs[i].clear {
                return self.await_page(false);
            }
        for i in shown {
            self.blank(i);
        }
        self.fade_cards(dx);
    }

    /// It begins when macOS gets to show it, which a page that is put back may
    /// hold up: those before go when it is over, not by the clock.
    fn fade_cards(&mut self, dx: f64) {
        use objc2_quartz_core::CATransaction;
        self.fade_for(MOTION + LATE);
        if let Some(t) = self.w.fades {
            let id = self.w.id;
            let done = RcBlock::new(move || dispatch_to(Some(id), Event::Faded(t)));
            CATransaction::begin();
            unsafe { CATransaction::setCompletionBlock(Some(&done)) };
            let back = self.w.way_back.take();
            self.glide_cards(dx, back);
            CATransaction::commit();
        }
    }

    pub(super) fn faded(&mut self, until: Instant) {
        if self.w.fades == Some(until) {
            self.w.fades = None;
            self.layout();
        }
    }

    /// From what is seen of it to all of it.
    fn fade_from(view: &NSView, from: f64) {
        let Some(layer) = view.layer() else { return };
        layer.removeAnimationForKey(ns_string!("dim-opacity"));
        if from < 1.0 {
            layer.addAnimation_forKey(&ease("opacity", from, 1.0), Some(ns_string!("dim-opacity")));
        }
    }

    fn glide_cards(&self, dx: f64, back: Option<(f64, usize)>) {
        if let Some((from, after)) = back {
            for card in self.cards() {
                Self::fade_from(card, from);
                if let Some(layer) = card.layer() {
                    layer.removeAnimationForKey(ns_string!("dim-fill"));
                }
            }
            for place in &self.w.leaving[after.min(self.w.leaving.len())..] {
                still(|| self.w.root.addSubview_positioned_relativeTo(place, NSWindowOrderingMode::Above, Some(&self.w.aside)));
                Self::fade_out(place);
            }
            return;
        }
        // The cards fade, and the pages move in them: beside a card that moved
        // too, bare ink would show.
        for (card, &i) in self.cards().into_iter().zip(&self.on_screen()) {
            Self::glide(card, 0.0, true);
            // (The page before may have left its own there.)
            if let Some(layer) = card.layer() {
                layer.removeAnimationForKey(ns_string!("dim-fill"));
            }
            let tab = &self.w.tabs[i];
            if let Some(web) = tab.web.as_ref().filter(|_| dx != 0.0) {
                if tab.drawn && !tab.clear {
                    self.fill_card(web, card);
                }
                Self::glide(web, dx, false);
            }
        }
        // Through a see-through page they would show until the end; and one of
        // those would, in the gap between two.
        let through = self.on_screen().iter().any(|&t| self.w.tabs[t].clear);
        let bare = |place: &NSView| self.w.tabs.iter().filter(|t| t.clear).filter_map(|t| t.web.as_ref()).any(|web| unsafe { web.superview() }.is_some_and(|v| std::ptr::eq(&*v, place)));
        self.w.leaving.iter().filter(|place| through || bare(place)).for_each(|place| Self::fade_out(place));
    }

    /// The pages on screen make way for others, in other cards or of another
    /// space. They stay where they are, under them: the new ones would fade in
    /// from nothing, and two light pages would blink.
    pub(super) fn leave_pages(&mut self) {
        let moves = self.motion() && self.w.window.isVisible();
        // Halfway in, those before still show through.
        let shown = seen(&self.w.content);
        let card_halfway = moves && shown < 0.999 && !self.w.leaving.is_empty();
        let page_halfway = moves && self.halfway();
        self.stop_waiting();
        let below: Vec<_> = if page_halfway { self.w.deep.drain(..).chain(self.w.under.take()).collect() } else { Vec::new() };
        if let Some(old) = self.w.under.take() {
            self.take_out(&old);
        }
        self.drop_deep();
        if !card_halfway {
            self.drop_leaving();
        }
        while self.w.leaving.len() > DEEP {
            let place = self.w.leaving.remove(0);
            place.subviews().iter().for_each(|page| page.removeFromSuperview());
            place.removeFromSuperview();
        }
        if !moves {
            return;
        }
        // (Nobody saw it.)
        if card_halfway && shown < 0.01 {
            return self.start_fade();
        }
        let mut leaving = Vec::new();
        let pages: Vec<_> = self.on_screen().into_iter().map(|i| self.w.tabs[i].web.clone()).collect();
        for (web, card) in pages.into_iter().zip(self.cards()) {
            // (One showing a video full screen is elsewhere.)
            let Some(web) = web.filter(|w| unsafe { w.superview() }.is_some_and(|v| std::ptr::eq(&*v, card))) else { continue };
            let place = NSView::new(self.mtm);
            place.setWantsLayer(true);
            let (much, off) = (seen(&web), aside(&web));
            let below: Vec<_> = if leaving.is_empty() { below.iter().map(|page| (page, seen(page), in_front(page))).collect() } else { Vec::new() };
            still(|| {
                place.setFrame(card.frame());
                set_radius(&place, PAGE_RADIUS);
                if let Some(layer) = place.layer() {
                    layer.setMasksToBounds(true);
                }
                self.w.root.addSubview_positioned_relativeTo(&place, NSWindowOrderingMode::Below, Some(&self.w.content));
                for (page, ..) in below.iter().filter(|b| !b.2) {
                    place.addSubview(page);
                }
                web.setFrame(place.bounds());
                place.addSubview(&web);
                for (page, ..) in below.iter().filter(|b| b.2) {
                    place.addSubview(page);
                }
            });
            // All of it goes on from where it is.
            if page_halfway {
                Self::fade_from(&web, much);
            }
            if off != 0.0 && !self.w.tabs.iter().any(|t| t.clear && t.web.as_ref() == Some(&web)) {
                let color = unsafe { web.underPageBackgroundColor() };
                set_bg(&place, &color);
            }
            Self::glide(&web, off, false);
            for (page, much, front) in &below {
                if let Some(layer) = page.layer().filter(|_| *front || *much < 1.0) {
                    let out = ease("opacity", *much, 0.0);
                    out.setFillMode(unsafe { objc2_quartz_core::kCAFillModeBoth });
                    out.setRemovedOnCompletion(false);
                    layer.addAnimation_forKey(&out, Some(ns_string!("dim-out")));
                }
            }
            if let Some(layer) = place.layer().filter(|_| card_halfway) {
                still(|| layer.setOpacity(shown as f32));
                let on = ease("opacity", shown, 1.0);
                on.setFillMode(unsafe { objc2_quartz_core::kCAFillModeBoth });
                on.setRemovedOnCompletion(false);
                layer.addAnimation_forKey(&on, Some(ns_string!("dim-opacity")));
            }
            leaving.push(place);
        }
        self.w.leaving.append(&mut leaving);
        self.start_fade();
    }

    pub(super) fn page_gone(&mut self, web: usize) {
        let is = |w: &Retained<WKWebView>| Retained::as_ptr(w) as usize == web;
        if let Some(at) = self.w.deep.iter().position(is) {
            // (What was to cover it may fade out by now. It goes with that.)
            let above = self.w.deep[at + 1..].iter().chain(&self.w.under).chain(self.page());
            if in_front(&self.w.deep[at]) || !above.into_iter().any(|page| covers(page)) {
                return;
            }
            let old = self.w.deep.remove(at);
            Self::fade_in_again(&old);
            return self.take_out(&old);
        }
        // (Word of an earlier turn, while it shows through again.)
        // (One turned back again ends early, and tells of a page that only now
        // begins to fade out.)
        let comes = self.page().is_some_and(|web| comes_in(web));
        let Some(old) = self.w.under.take_if(|w| is(w) && if in_front(w) { seen(w) < 0.02 } else { !comes }) else { return };
        self.drop_deep();
        Self::fade_in_again(&old);
        self.take_out(&old);
    }

    /// Take a page that was under another out of this window, unless it is the
    /// one on screen by now, or in another window.
    pub(super) fn take_out(&self, old: &WKWebView) {
        let here = unsafe { old.superview() }.is_some_and(|v| std::ptr::eq(&*v, &*self.w.content));
        if here && !self.on_screen().iter().any(|&i| self.w.tabs[i].holds(old as *const WKWebView as usize)) {
            old.removeFromSuperview();
        }
    }

    /// The page on screen makes way before anything was seen of it, over the
    /// two that were there (`leaving`): those stay for the next one.
    pub(super) fn never_seen(&mut self) -> bool {
        if !self.w.awaited.as_ref().is_some_and(|a| a.card) || !self.stop_waiting() {
            return false;
        }
        self.w.unseen = true;
        self.start_fade();
        true
    }

    /// Are the pages about to be shown still seen in `leaving`? See `Win::way_back`.
    pub(super) fn way_back(&self) -> Option<(f64, usize)> {
        if self.w.leaving.is_empty() || !self.comes_back() {
            return None;
        }
        let from = |i: &usize| {
            let place = unsafe { self.w.tabs[*i].web.as_ref()?.superview() }?;
            Some((seen(&place), self.w.leaving.iter().position(|v| *v == place)?))
        };
        let places: Vec<_> = self.on_screen().iter().filter_map(from).collect();
        let last = places.iter().map(|p| p.1).max()?;
        Some((places.iter().map(|p| p.0).fold(1.0, f64::min), last + 1))
    }

    /// Are the pages of the tabs on screen still where they were before they
    /// made way?
    pub(super) fn comes_back(&self) -> bool {
        self.on_screen().iter().all(|&i| self.w.tabs[i].web.as_ref().and_then(|w| unsafe { w.superview() }).is_some_and(|v| self.w.leaving.contains(&v)))
    }

    /// The page on screen is about to make way for another in the same space:
    /// it stays under that one while that fades in.
    pub(super) fn keep_under(&mut self) {
        if self.never_seen() {
            return;
        }
        // One that nobody saw yet leaves the one before it there.
        if self.stop_waiting() && self.w.under.is_some() {
            return;
        }
        let halfway = self.halfway();
        if let Some(old) = self.w.under.take() {
            // It still shows through: without it the page would darken.
            if halfway && self.w.deep.len() < DEEP {
                self.w.deep.push(old);
            } else {
                self.drop_deep();
                Self::fade_in_again(&old);
                self.take_out(&old);
            }
        }
        if self.motion() && !self.in_motion && !self.w.dragging && self.on_screen().len() == 1 {
            self.w.under = self.page().cloned();
        }
    }

    /// Fade a view in, or out (`come`), while it grows or shrinks by `by` about
    /// its middle; then `done`.
    pub(super) fn settle(view: &NSView, come: bool, by: f64, done: impl Fn() + 'static) {
        let Some(layer) = view.layer() else { return done() };
        // One that has not left yet comes back from where it is.
        let seen = unsafe { layer.presentationLayer() }.map_or(0.0, |l| f64::from(l.opacity()));
        let (size, anchor) = (layer.bounds().size, layer.anchorPoint());
        let (from, to) = if come { (1.0 - by, 1.0) } else { (1.0, 1.0 - by) };
        let off = |scale: f64, length: f64, at: f64| (0.5 - at) * length * (1.0 - scale);
        let done = RcBlock::new(done);
        still(|| view.setAlphaValue(if come { 1.0 } else { 0.0 }));
        objc2_quartz_core::CATransaction::begin();
        unsafe { objc2_quartz_core::CATransaction::setCompletionBlock(Some(&done)) };
        for (path, from, to) in [
            ("opacity", if come { seen } else { 1.0 }, if come { 1.0 } else { 0.0 }),
            ("transform.scale", from, to),
            ("transform.translation.x", off(from, size.width, anchor.x), off(to, size.width, anchor.x)),
            ("transform.translation.y", off(from, size.height, anchor.y), off(to, size.height, anchor.y)),
        ] {
            layer.addAnimation_forKey(&ease(path, from, to), Some(&ns(&format!("dim-{path}"))));
        }
        objc2_quartz_core::CATransaction::commit();
    }

    /// A light tap on the trackpad (felt only while a finger is on it), for
    /// swipes and drags. Not for clicks: the trackpad clicks by itself then,
    /// and the two clash.
    pub(super) fn tap(&self, pattern: NSHapticFeedbackPattern) {
        if self.motion() {
            NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(pattern, NSHapticFeedbackPerformanceTime::Now);
        }
    }
}
