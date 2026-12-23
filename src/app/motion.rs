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

/// The background of the page in a web view, which Dim otherwise covers with
/// its own where a page is pulled past its end.
fn page_color(web: &WKWebView) -> Retained<NSColor> {
    unsafe {
        let ours = web.underPageBackgroundColor();
        web.setUnderPageBackgroundColor(None);
        let color = web.underPageBackgroundColor();
        web.setUnderPageBackgroundColor(Some(&ours));
        color
    }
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

/// Dim's one duration and curve, for a number of a layer's.
fn ease(path: &str, from: f64, to: f64) -> Retained<objc2_quartz_core::CABasicAnimation> {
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
        rect(was.origin.x + now.0.x - model.x, was.origin.y, now.1.width, now.1.height)
    }

    /// Give the page its new size while the card around it slides there from
    /// `from`. It is laid out once, not at every step, and stands still on
    /// screen: a page that takes its time would otherwise be carried along by
    /// the card's edge and catch up later.
    pub(super) fn settle_page(&self, web: &WKWebView, from: NSRect) {
        let (to, size) = (self.w.content.frame(), self.w.content.bounds());
        if !self.in_motion || from.size.width == to.size.width {
            return web.setFrame(size);
        }
        still(|| web.setFrame(size));
        let Some(layer) = web.layer() else { return };
        let dx = to.origin.x - from.origin.x;
        let along = ease("transform.translation.x", dx, 0.0);
        along.setAdditive(true);
        layer.addAnimation_forKey(&along, Some(ns_string!("dim-still")));
        // Where the page does not reach yet, the card has the page's color.
        if let Some(card) = self.w.content.layer().filter(|_| !self.w.clear) {
            let color = page_color(web).CGColor();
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

    /// A light tap on the trackpad (felt only while a finger is on it), for
    /// swipes and drags. Not for clicks: the trackpad clicks by itself then,
    /// and the two clash.
    pub(super) fn tap(&self, pattern: NSHapticFeedbackPattern) {
        if self.motion() {
            NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(pattern, NSHapticFeedbackPerformanceTime::Now);
        }
    }
}
