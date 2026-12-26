//! A page that opens like a drop: from where a tab was let go outwards, with a
//! liquid edge.

use super::*;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_quartz_core::{CAKeyframeAnimation, CALayer, CAShapeLayer, CATransaction};

/// How long the drop runs. It has filled its half of the window after about
/// two thirds of that; the rest is its edge leaving the corners.
const POUR: f64 = 0.3;
/// How fast it is: a spring that does not swing, in radians a second.
const PULL: f64 = 16.0;
/// Pictures of it on the way, and points around its edge. (The display fills
/// in what is between them.)
const STEPS: usize = 16;
const POINTS: usize = 96;

/// How far out the drop is after `t` seconds on its way to `far`.
fn reach(t: f64, far: f64) -> f64 {
    far - (far - 6.0) * (1.0 + PULL * t) * (-PULL * t).exp()
}

/// How much further out its edge is at an angle: waves that calm down.
fn wave(angle: f64, seed: f64, left: f64) -> f64 {
    1.0 + 0.09 * (left / 160.0).min(1.0) * ((3.0 * angle + seed).sin() + 0.6 * (5.0 * angle + 2.3 * seed).sin())
}

/// How far it has to go from `at` to cover all of a card, waves and all.
fn whole(at: NSPoint, size: NSSize) -> f64 {
    let (x, y) = (at.x.max(size.width - at.x), at.y.max(size.height - at.y));
    x.hypot(y) * 1.2
}

fn blob(at: NSPoint, r: f64, left: f64, seed: f64) -> objc2_core_foundation::CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    for i in 0..POINTS {
        let angle = i as f64 / POINTS as f64 * std::f64::consts::TAU;
        let r = r * wave(angle, seed, left);
        let (x, y) = (at.x + angle.cos() * r, at.y + angle.sin() * r);
        unsafe {
            if i == 0 {
                CGMutablePath::move_to_point(Some(&path), std::ptr::null(), x, y);
            } else {
                CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), x, y);
            }
        }
    }
    CGMutablePath::close_subpath(Some(&path));
    path
}

impl App {
    /// Open the page in `card` from a point of the window. The card is already
    /// where it belongs; only how much of it shows changes, and the display
    /// does that by itself.
    pub(super) fn pour(&self, card: &NSView, at: NSPoint) {
        let Some(layer) = card.layer().filter(|_| self.motion()) else { return self.poured() };
        let at = card.convertPointToLayer(card.convertPoint_fromView(at, Some(&self.w.root)));
        let far = whole(at, card.bounds().size);
        // Another shape each time.
        let seed = f64::from(self.w.root.window().map_or(0, |_| now() as u32 % 60)) / 10.0;
        let paths: Vec<_> = (0..=STEPS)
            .map(|i| {
                let r = reach(POUR * i as f64 / STEPS as f64, far);
                blob(at, r, far - r, seed)
            })
            .collect();
        let values: Vec<&AnyObject> = paths.iter().map(|p| { let p: &CGPath = p; p.as_ref() }).collect();
        let anim = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("path")));
        unsafe { anim.setValues(Some(&NSArray::from_slice(&values))) };
        super::motion::from_the_start(&anim);
        anim.setDuration(POUR);
        let mask = CAShapeLayer::new();
        mask.setPath(paths.last().map(|p| { let p: &CGPath = p; p }));
        let id = self.w.id;
        let done = {
            let (layer, mask) = (layer.clone(), mask.clone());
            RcBlock::new(move || {
                let shape: &CALayer = &mask;
                if layer.mask().is_some_and(|m| std::ptr::eq(&*m, shape)) {
                    unsafe { layer.setMask(None) };
                }
                dispatch_to(Some(id), Event::Poured);
            })
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        unsafe {
            CATransaction::setCompletionBlock(Some(&done));
            layer.setMask(Some(&mask));
        }
        mask.addAnimation_forKey(&anim, Some(ns_string!("dim-pour")));
        CATransaction::commit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_covers_the_whole_page() {
        let size = NSSize::new(900.0, 700.0);
        for at in [NSPoint::new(0.0, 0.0), NSPoint::new(450.0, 350.0), NSPoint::new(880.0, 10.0)] {
            let far = whole(at, size);
            let corner = far / 1.2;
            let r = reach(POUR, far);
            assert!(reach(0.0, far) < 10.0);
            for i in 0..360 {
                let edge = r * wave(f64::from(i).to_radians(), 1.0, far - r);
                assert!(edge > corner * 0.99, "{edge} of {corner}");
            }
        }
    }
}
