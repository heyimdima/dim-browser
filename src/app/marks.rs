//! What moves in a tab by itself: the ring around its icon while its page
//! loads, and the bars while that makes sound. Both are drawn by the display;
//! Dim only says how far, and when.

use super::*;
use objc2_core_graphics::CGMutablePath;
use objc2_quartz_core::{CAFrameRateRange, CAKeyframeAnimation, CALayer, CAMediaTimingFunction, CAShapeLayer, CATransaction, CATransform3D};

const RING_R: f64 = 9.5;
/// How long the ring takes to where the page now is.
const RING_STEP: f64 = 0.18;
/// The three bars: how high each stands when they do not move, how long it
/// takes up and down, and where in that it starts.
const BARS: [(f64, f64, f64); 3] = [(0.55, 0.9, 0.0), (1.0, 0.7, 0.3), (0.75, 1.1, 0.6)];
const BAR_W: f64 = 2.5;
const BAR_H: f64 = 11.0;

pub(super) struct Marks {
    ring: Retained<CAShapeLayer>,
    bars: Retained<CALayer>,
    /// How far the page is, if the ring shows.
    load: Cell<Option<f64>>,
    moving: Cell<bool>,
}

/// Change layers at once, without the short fade they have by themselves.
fn at_once(f: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    f();
    CATransaction::commit();
}

impl Marks {
    pub(super) fn new(pill: &NSView) -> Self {
        let path = CGMutablePath::new();
        let top = -std::f64::consts::FRAC_PI_2;
        unsafe { CGMutablePath::add_arc(Some(&path), std::ptr::null(), 0.0, 0.0, RING_R, top, top + std::f64::consts::TAU, false) };
        let ring = CAShapeLayer::new();
        ring.setPath(Some(&path));
        ring.setFillColor(None);
        ring.setLineWidth(1.75);
        ring.setLineCap(unsafe { objc2_quartz_core::kCALineCapRound });
        ring.setStrokeEnd(0.0);
        ring.setOpacity(0.0);
        ring.setContentsScale(2.0);
        let bars = CALayer::new();
        bars.setBounds(rect(0.0, 0.0, 3.0 * BAR_W + 4.0, BAR_H));
        for (i, (rest, _, _)) in BARS.iter().enumerate() {
            let bar = CALayer::new();
            bar.setBounds(rect(0.0, 0.0, BAR_W, BAR_H));
            bar.setCornerRadius(BAR_W / 2.0);
            // It grows from its foot. (Tabs count from the top.)
            bar.setAnchorPoint(NSPoint::new(0.0, 1.0));
            bar.setPosition(NSPoint::new(i as f64 * (BAR_W + 2.0), BAR_H));
            bar.setTransform(CATransform3D::new_scale(1.0, *rest, 1.0));
            bars.addSublayer(&bar);
        }
        bars.setHidden(true);
        if let Some(layer) = pill.layer() {
            layer.addSublayer(&ring);
        }
        Self { ring, bars, load: Cell::new(None), moving: Cell::new(false) }
    }

    pub(super) fn loading(&self) -> bool {
        self.load.get().is_some()
    }

    /// The middle of the tab's icon, which the bars may be in place of.
    pub(super) fn center(&self, at: NSPoint) {
        if self.ring.position() == at {
            return;
        }
        at_once(|| {
            self.ring.setPosition(at);
            if self.bars.superlayer().is_some_and(|l| self.ring.superlayer().is_some_and(|m| std::ptr::eq(&*l, &*m))) {
                self.bars.setPosition(at);
            }
        });
    }

    /// Close the ring as far as the page is (none: it has loaded, and the ring
    /// goes). True if it came or went.
    pub(super) fn set_load(&self, load: Option<f64>, color: &NSColor, motion: bool) -> bool {
        let was = self.load.replace(load);
        if was == load {
            return false;
        }
        if was.is_none() {
            at_once(|| {
                self.ring.setStrokeColor(Some(&color.CGColor()));
                self.ring.setStrokeEnd(0.0);
            });
        }
        CATransaction::begin();
        CATransaction::setDisableActions(!motion);
        CATransaction::setAnimationDuration(RING_STEP);
        self.ring.setStrokeEnd(load.unwrap_or(1.0));
        self.ring.setOpacity(if load.is_some() { 1.0 } else { 0.0 });
        CATransaction::commit();
        was.is_some() != load.is_some()
    }

    /// Show the bars in the middle of `home`, or not; and whether they move.
    pub(super) fn set_bars(&self, home: Option<(&NSView, NSPoint)>, color: &NSColor, moving: bool) {
        let Some((home, at)) = home else {
            if !self.bars.isHidden() {
                at_once(|| self.bars.setHidden(true));
            }
            return;
        };
        let Some(layer) = home.layer() else { return };
        at_once(|| {
            let moved = self.bars.superlayer().is_none_or(|l| !std::ptr::eq(&*l, &*layer));
            if moved {
                layer.addSublayer(&self.bars);
            }
            self.bars.setPosition(at);
            let turned = self.moving.replace(moving) != moving;
            let fresh = moved || turned || self.bars.isHidden();
            self.bars.setHidden(false);
            for (bar, (_, takes, from)) in unsafe { self.bars.sublayers() }.iter().flat_map(|l| l.iter()).zip(BARS) {
                bar.setBackgroundColor(Some(&color.CGColor()));
                if fresh {
                    bar.removeAllAnimations();
                    if moving {
                        bar.addAnimation_forKey(&dance(takes, from), Some(ns_string!("dim-bar")));
                    }
                }
            }
        });
    }
}

/// Up and down, for as long as there is sound.
fn dance(takes: f64, from: f64) -> Retained<CAKeyframeAnimation> {
    let anim = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("transform.scale.y")));
    let numbers = |all: &[f64]| NSArray::from_retained_slice(&all.iter().map(|n| NSNumber::new_f64(*n)).collect::<Vec<_>>());
    let heights = numbers(&[0.3, 1.0, 0.55, 0.3]);
    // SAFETY: an array of numbers is an array of objects.
    unsafe { anim.setValues(Some(heights.cast_unchecked::<AnyObject>())) };
    anim.setKeyTimes(Some(&numbers(&[0.0, 0.35, 0.65, 1.0])));
    let soft = CAMediaTimingFunction::functionWithName(unsafe { objc2_quartz_core::kCAMediaTimingFunctionEaseInEaseOut });
    anim.setTimingFunctions(Some(&NSArray::from_slice(&[&*soft, &*soft, &*soft])));
    anim.setDuration(takes);
    anim.setTimeOffset(from);
    anim.setRepeatCount(f32::INFINITY);
    anim.setRemovedOnCompletion(false);
    // Each step has the display draw the window again, and music plays for
    // hours: few of them do for three small bars.
    anim.setPreferredFrameRateRange(CAFrameRateRange::new(8.0, 15.0, 15.0));
    anim
}
