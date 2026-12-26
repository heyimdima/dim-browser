//! The tabs change sides: from the sidebar to the top bar, or back. They do not
//! fly there. The new ones are in their place at once, and the edge of the
//! sidebar uncovers or covers them on its way, while a picture of the old ones
//! stands where they were.

use super::*;
use motion::{aside, ease, jump, still};
use objc2_core_graphics::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo};
use objc2_quartz_core::{CALayer, kCAFillModeBoth};

const PATH: &str = "transform.translation.x";

/// See `Win::changed`.
pub(super) struct Changed {
    old: Option<Retained<NSView>>,
    /// The sidebar's right edge came from here, if this was not its first turn.
    pub(super) from: f64,
    until: Instant,
}

/// Move a layer sideways and have it stay there.
fn send(layer: &CALayer, from: f64, to: f64) {
    let way = ease(PATH, from, to);
    way.setFillMode(unsafe { kCAFillModeBoth });
    way.setRemovedOnCompletion(false);
    layer.addAnimation_forKey(&way, Some(ns_string!("dim-side")));
}

/// Show a view only to the right of an edge that goes from `from` to `to`.
fn uncover(view: &NSView, from: f64, to: f64) {
    let Some(layer) = view.layer() else { return };
    let mask = CALayer::new();
    mask.setAnchorPoint(NSPoint::new(0.0, 0.0));
    mask.setBounds(view.bounds());
    mask.setBackgroundColor(Some(&white(1.0).CGColor()));
    send(&mask, from, to);
    unsafe { layer.setMask(Some(&mask)) };
}

impl App {
    /// What a view looks like, in a view of its own right above it.
    fn picture(&self, view: &NSView) -> Option<Retained<NSView>> {
        let (size, scale) = (view.bounds().size, self.w.window.backingScaleFactor());
        let (w, h) = ((size.width * scale).ceil() as usize, (size.height * scale).ceil() as usize);
        if w < 1 || h < 1 {
            return None;
        }
        // (As the screen has it, so that nothing needs converting.)
        let space = self.w.window.colorSpace()?.CGColorSpace()?;
        let how = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
        let ctx = unsafe { CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, 0, Some(&space), how) }?;
        // (A layer draws itself from the top down here, a bitmap runs up.)
        CGContext::translate_ctm(Some(&ctx), 0.0, h as f64);
        CGContext::scale_ctm(Some(&ctx), scale, -scale);
        view.layer()?.renderInContext(&ctx);
        let image = CGBitmapContextCreateImage(Some(&ctx))?;
        let copy = NSView::new(self.mtm);
        copy.setWantsLayer(true);
        copy.setFrame(view.frame());
        let layer = copy.layer()?;
        unsafe { layer.setContents(Some((*image).as_ref())) };
        layer.setContentsScale(scale);
        self.w.root.addSubview_positioned_relativeTo(&copy, NSWindowOrderingMode::Above, Some(view));
        Some(copy)
    }

    /// Before a layout: is this the one that has the tabs change sides?
    /// `side_w`: how wide the sidebar will be.
    pub(super) fn change_sides(&mut self, side_w: f64) -> bool {
        let vertical = self.config.vertical_tabs;
        let turns = self.w.pills_vertical == Some(!vertical);
        if !turns && self.w.changed.as_ref().is_none_or(|c| Instant::now() < c.until) {
            return false;
        }
        let before = self.w.changed.take();
        let moves = turns && self.in_motion;
        still(|| {
            // Where the sidebar's edge is seen now.
            let width = self.w.sidebar.frame().size.width;
            let seen: &NSView = before.as_ref().filter(|_| vertical).and_then(|c| c.old.as_deref()).unwrap_or(&self.w.sidebar);
            let edge = if self.w.sidebar.isHidden() && std::ptr::eq(seen, &**self.w.sidebar) { 0.0 } else { width + aside(seen) };
            if let Some(layer) = self.w.tabbar.layer() {
                unsafe { layer.setMask(None) };
            }
            if moves {
                let old: &NSView = if vertical { &self.w.tabbar } else { &self.w.sidebar };
                let old = (!old.isHidden()).then(|| self.picture(old)).flatten();
                match &old {
                    Some(tabs) if vertical => uncover(tabs, edge, side_w),
                    Some(side) => {
                        side.layer().iter().for_each(|l| send(l, edge - width, -width));
                        uncover(&self.w.tabbar, edge, 0.0);
                    }
                    None => {}
                }
                self.w.changed = Some(Changed { old, from: edge, until: Instant::now() + Duration::from_secs_f64(MOTION) });
            }
            if let Some(old) = before.and_then(|c| c.old) {
                old.removeFromSuperview();
            }
        });
        if moves {
            let id = self.w.id;
            let when = dispatch2::DispatchTime::NOW.time((MOTION * 1.1e9) as i64);
            let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch_to(Some(id), Event::Layout));
        }
        turns
    }

    /// Lay the tabs out, on whichever side they are.
    pub(super) fn layout_tabs(&mut self, w: f64, panel_w: f64, content_h: f64) {
        self.w.rows.clear();
        let end = if self.config.vertical_tabs { self.layout_side_tabs(panel_w, content_h) } else { self.layout_top_tabs(w) };
        self.w.plus.setFrame(rect(end, 0.0, 28.0, PILL_H));
        self.layout_naming();
    }

    /// The same, right after they changed sides: without a way there.
    pub(super) fn settle_tabs(&mut self, w: f64, panel_w: f64, content_h: f64) {
        let moves = std::mem::take(&mut self.in_motion);
        still(|| self.layout_tabs(w, panel_w, content_h));
        for tab in &self.w.tabs {
            jump(&tab.view.pill, tab.view.pill.frame());
        }
        for fv in &self.w.folder_views {
            jump(&fv.row, fv.row.frame());
        }
        self.in_motion = moves;
    }
}
