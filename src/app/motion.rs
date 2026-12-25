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

/// How long to wait at most for a page to draw itself at a new size.
const HOLD: f64 = 0.6;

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

/// Dim's one duration and curve, for a number of a layer's.
pub(super) fn ease(path: &str, from: f64, to: f64) -> Retained<objc2_quartz_core::CABasicAnimation> {
    let anim = objc2_quartz_core::CABasicAnimation::animationWithKeyPath(Some(&ns(path)));
    unsafe {
        anim.setFromValue(Some(&NSNumber::new_f64(from)));
        anim.setToValue(Some(&NSNumber::new_f64(to)));
    }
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
        f(self);
        self.in_motion = false;
        NSAnimationContext::endGrouping();
    }

    /// Put `view` at `frame`. In motion it gets there from where it is now
    /// seen, moved by the display itself, however busy Dim or a page is.
    /// Returns where that is from.
    pub(super) fn slide(&self, view: &NSView, frame: NSRect) -> NSRect {
        Self::slide_if(self.in_motion, view, frame)
    }

    /// The same for something that moves by itself, not as part of a layout.
    pub(super) fn slide_now(&self, view: &NSView, frame: NSRect) {
        Self::slide_if(self.motion(), view, frame);
    }

    fn slide_if(moves: bool, view: &NSView, frame: NSRect) -> NSRect {
        let Some(layer) = view.layer().filter(|_| moves) else {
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

    /// Give the page its new size while the card around it slides there from
    /// `from`. It is laid out once, not at every step, and stands still on
    /// screen: a page that takes its time would otherwise be carried along by
    /// the card's edge and catch up later.
    pub(super) fn settle_page(&self, web: &WKWebView, card: &NSView, from: NSRect) {
        let (to, size) = (card.frame(), card.bounds());
        let (dx, dy) = (to.origin.x - from.origin.x, to.origin.y - from.origin.y);
        if !self.in_motion || from.size.width == to.size.width && dy == 0.0 {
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
        // Where the page does not reach yet, the card has the page's color.
        if let Some(card) = card.layer().filter(|_| !self.is_clear(card)) {
            let color = unsafe { web.underPageBackgroundColor() }.CGColor();
            let color: &AnyObject = (*color).as_ref();
            let fill = objc2_quartz_core::CABasicAnimation::animationWithKeyPath(Some(ns_string!("backgroundColor")));
            unsafe {
                fill.setFromValue(Some(color));
                fill.setToValue(Some(color));
            }
            fill.setDuration(HOLD);
            card.addAnimation_forKey(&fill, Some(ns_string!("dim-fill")));
        }
        // Until the page is drawn at the new size, its old drawing stays
        // where it was. (Not public; without it that jumps for a moment.)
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
            Self::fade_out(old);
        }
        CATransaction::commit();
    }

    /// Until it is taken away.
    pub(super) fn fade_out(view: &NSView) {
        let Some(layer) = view.layer() else { return };
        // (From where it is, if it was still coming.)
        let now = unsafe { layer.presentationLayer() }.map_or(1.0, |seen| seen.opacity() as f64);
        let out = ease("opacity", now, 0.0);
        out.setFillMode(unsafe { objc2_quartz_core::kCAFillModeForwards });
        out.setRemovedOnCompletion(false);
        layer.addAnimation_forKey(&out, Some(ns_string!("dim-out")));
    }

    /// Undo `fade_out`.
    pub(super) fn fade_in_again(view: &NSView) {
        if let Some(layer) = view.layer() {
            layer.removeAnimationForKey(ns_string!("dim-out"));
        }
    }

    /// Something fades in over what was there, which `fades_done` clears away
    /// afterwards, as part of a layout.
    pub(super) fn start_fade(&mut self) {
        self.w.fades = Some(Instant::now() + Duration::from_secs_f64(MOTION));
        let id = self.w.id;
        let when = dispatch2::DispatchTime::NOW.time((MOTION * 1.1e9) as i64);
        let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch_to(Some(id), Event::Layout));
    }

    pub(super) fn fades_done(&mut self) {
        if self.w.fades.is_none_or(|t| Instant::now() >= t) {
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
    pub(super) fn bring_pages(&self, dx: f64) {
        if !self.motion() {
            return;
        }
        // (The cards, not the pages in them: those would be cut at one side
        // and leave a gap at the other, twice with two pages.)
        for card in self.cards().into_iter().filter(|c| !c.isHidden()) {
            Self::glide(card, dx, true);
        }
        // Through a see-through page they would show until the end.
        if self.on_screen().iter().any(|&t| self.w.tabs[t].clear) {
            self.w.leaving.iter().for_each(|v| Self::fade_out(v));
        }
    }

    /// The pages on screen make way for others, in other cards or of another
    /// space. They stay where they are, under them: the new ones would fade in
    /// from nothing, and two light pages would blink.
    pub(super) fn leave_pages(&mut self) {
        if let Some(old) = self.w.under.take() {
            self.take_out(&old);
        }
        self.drop_leaving();
        if !self.motion() || !self.w.window.isVisible() {
            return;
        }
        let mut leaving = Vec::new();
        let pages: Vec<_> = self.on_screen().into_iter().map(|i| self.w.tabs[i].web.clone()).collect();
        for (web, card) in pages.into_iter().zip(self.cards()) {
            // (One showing a video full screen is elsewhere.)
            let Some(web) = web.filter(|w| unsafe { w.superview() }.is_some_and(|v| std::ptr::eq(&*v, card))) else { continue };
            let place = NSView::new(self.mtm);
            place.setWantsLayer(true);
            still(|| {
                place.setFrame(card.frame());
                set_radius(&place, PAGE_RADIUS);
                if let Some(layer) = place.layer() {
                    layer.setMasksToBounds(true);
                }
                self.w.root.addSubview_positioned_relativeTo(&place, NSWindowOrderingMode::Below, Some(&self.w.content));
                web.setFrame(place.bounds());
                place.addSubview(&web);
            });
            leaving.push(place);
        }
        self.w.leaving = leaving;
        self.start_fade();
    }

    pub(super) fn page_gone(&mut self, web: usize) {
        let Some(old) = self.w.under.take_if(|w| Retained::as_ptr(w) as usize == web) else { return };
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

    /// The page on screen is about to make way for another in the same space:
    /// it stays under that one while that fades in.
    pub(super) fn keep_under(&mut self) {
        // (Two pages at a time are enough.)
        if let Some(old) = self.w.under.take() {
            self.take_out(&old);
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
