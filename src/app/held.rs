//! The tab in the hand while it is dragged: lifted off its row, with a shadow,
//! and leaning a little into the way it goes.

use super::*;
use objc2_core_graphics::CGPath;
use objc2_quartz_core::{CAKeyframeAnimation, CALayer, CATransaction, CATransform3D};

/// Room around the tab for its shadow, and for leaning.
const ROOM: f64 = 44.0;
const LIFT: f64 = 1.04;
/// The most it leans, in degrees, and how long it takes to hang straight.
const LEAN: f64 = 5.0;
const SWING: f64 = 0.4;

/// It rides in a small window of its own, so it can follow the pointer past
/// the edges of the one it is from.
pub(super) struct Held {
    window: Retained<NSWindow>,
    tab: Retained<CALayer>,
    size: NSSize,
    /// Where in the tab it is held, from its bottom left.
    grab: NSPoint,
    x: f64,
    speed: f64,
}

impl Held {
    /// Follow the pointer, at `p` on the screen.
    pub(super) fn follow(&mut self, p: NSPoint, motion: bool) {
        self.window.setFrameOrigin(NSPoint::new(p.x - self.grab.x - ROOM, p.y - self.grab.y - ROOM));
        self.speed = self.speed * 0.7 + (p.x - self.x) * 0.3;
        self.x = p.x;
        if !motion {
            return;
        }
        // To the right is clockwise, which counts down here.
        let lean = -(self.speed * 0.45).clamp(-LEAN, LEAN).to_radians();
        let now = unsafe { self.tab.presentationLayer() }
            .and_then(|l| l.valueForKeyPath(ns_string!("transform.rotation.z")))
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map_or(0.0, |n| n.as_f64());
        if lean.abs() < 0.002 && now.abs() < 0.002 {
            return;
        }
        // It swings back by itself, unless the next move says otherwise.
        let numbers = |all: [f64; 3]| NSArray::from_retained_slice(&all.map(NSNumber::new_f64));
        let anim = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("transform.rotation.z")));
        let angles = numbers([now, lean, 0.0]);
        // SAFETY: an array of numbers is an array of objects.
        unsafe { anim.setValues(Some(angles.cast_unchecked::<AnyObject>())) };
        anim.setKeyTimes(Some(&numbers([0.0, 0.25, 1.0])));
        super::motion::from_the_start(&anim);
        anim.setDuration(SWING);
        self.tab.addAnimation_forKey(&anim, Some(ns_string!("dim-lean")));
    }

    pub(super) fn window(&self) -> &NSWindow {
        &self.window
    }

    /// Where the tab is on the screen.
    fn frame(&self) -> NSRect {
        let f = self.window.frame().origin;
        rect(f.x + ROOM, f.y + ROOM, self.size.width, self.size.height)
    }
}

impl App {
    /// Take the tab `i` in the hand, which went down on it at `down` (in the
    /// window).
    pub(super) fn lift_tab(&mut self, i: usize, down: NSPoint) {
        let v = &self.w.tabs[i].view;
        let bounds = v.pill.bounds();
        // Its icon and its name are enough.
        v.close.setHidden(true);
        v.hint.setHidden(true);
        v.icon.setHidden(false);
        let rep = v.pill.bitmapImageRepForCachingDisplayInRect(bounds);
        if let Some(rep) = &rep {
            v.pill.cacheDisplayInRect_toBitmapImageRep(bounds, rep);
        }
        *v.look.borrow_mut() = None;
        let on_screen = self.w.window.convertRectToScreen(v.pill.convertRect_toView(bounds, None));
        self.paint_tabs();
        let Some(image) = rep.and_then(|r| r.CGImage()) else { return };

        let size = on_screen.size;
        let p = self.w.window.convertPointToScreen(down);
        let grab = NSPoint::new((p.x - on_screen.origin.x).clamp(0.0, size.width), (p.y - on_screen.origin.y).clamp(0.0, size.height));
        let frame = rect(on_screen.origin.x - ROOM, on_screen.origin.y - ROOM, size.width + 2.0 * ROOM, size.height + 2.0 * ROOM);
        let fill = if self.w.ink.tone.is_some() { self.tab_fill(true, false) } else { rgb(0x2A2F3A, 1.0) };
        let tab = CALayer::new();
        let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(self.mtm), frame, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false) };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        let view = NSView::new(self.mtm);
        view.setWantsLayer(true);
        window.setContentView(Some(&view));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        tab.setBounds(rect(0.0, 0.0, size.width, size.height));
        // It hangs from where it is held.
        tab.setAnchorPoint(NSPoint::new(grab.x / size.width.max(1.0), grab.y / size.height.max(1.0)));
        tab.setPosition(NSPoint::new(ROOM + grab.x, ROOM + grab.y));
        unsafe { tab.setContents(Some((*image).as_ref())) };
        tab.setBackgroundColor(Some(&fill.CGColor()));
        tab.setCornerRadius(7.0);
        tab.setCornerCurve(unsafe { objc2_quartz_core::kCACornerCurveContinuous });
        tab.setShadowColor(Some(&NSColor::blackColor().CGColor()));
        tab.setShadowOpacity(0.5);
        tab.setShadowRadius(12.0);
        tab.setShadowOffset(NSSize::new(0.0, -8.0));
        let outline = unsafe { CGPath::with_rounded_rect(rect(0.0, 0.0, size.width, size.height), 7.0, 7.0, std::ptr::null()) };
        tab.setShadowPath(Some(&outline));
        tab.setTransform(CATransform3D::new_scale(LIFT, LIFT, 1.0));
        if let Some(layer) = view.layer() {
            layer.addSublayer(&tab);
        }
        if self.motion() {
            tab.addAnimation_forKey(&ease("transform.scale", 1.0, LIFT), Some(ns_string!("dim-lift")));
        }
        CATransaction::commit();
        unsafe { self.w.window.addChildWindow_ordered(&window, NSWindowOrderingMode::Above) };
        self.w.held = Some(Held { window, tab, size, grab, x: p.x, speed: 0.0 });
    }

    /// Let go of it: it is gone at once, or it falls into the page as a drop
    /// (`drip`). Returns where on the screen it was.
    pub(super) fn let_go(&mut self, drip: bool) -> Option<NSRect> {
        let held = self.w.held.take()?;
        let was = held.frame();
        let parent = self.w.window.clone();
        let window = held.window.clone();
        let gone = move || {
            parent.removeChildWindow(&window);
            window.orderOut(None);
        };
        if !drip || !self.motion() {
            gone();
            return Some(was);
        }
        let gone = RcBlock::new(gone);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        unsafe { CATransaction::setCompletionBlock(Some(&gone)) };
        let (sx, sy) = (14.0 / held.size.width.max(14.0), 14.0 / held.size.height.max(14.0));
        held.tab.setTransform(CATransform3D::new_scale(sx, sy, 1.0));
        held.tab.setOpacity(0.0);
        held.tab.removeAnimationForKey(ns_string!("dim-lean"));
        for (path, from, to) in [("transform.scale.x", LIFT, sx), ("transform.scale.y", LIFT, sy), ("opacity", 1.0, 0.0)] {
            held.tab.addAnimation_forKey(&ease(path, from, to), Some(&ns(path)));
        }
        CATransaction::commit();
        Some(was)
    }

    /// The tab with this id was let go among the tabs: it settles into its row
    /// from where it was held, if that was near them.
    pub(super) fn land(&self, id: u32, from: NSRect) {
        let Some(tab) = self.index_of(id).map(|i| &self.w.tabs[i]).filter(|_| self.motion()) else { return };
        let pill = &tab.view.pill;
        let Some(home) = (unsafe { pill.superview() }) else { return };
        let from = home.convertRect_fromView(self.w.window.convertRectFromScreen(from), None);
        let seen = home.visibleRect();
        let near = from.origin.x < seen.origin.x + seen.size.width && from.origin.x + from.size.width > seen.origin.x && from.origin.y < seen.origin.y + seen.size.height && from.origin.y + from.size.height > seen.origin.y;
        if pill.isHidden() || !near {
            return;
        }
        let to = pill.frame().origin;
        Self::fly(pill, from.origin.x - to.x, from.origin.y - to.y);
    }
}
