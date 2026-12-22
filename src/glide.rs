//! Smooth scrolling for plain mouse wheels.
//!
//! WebKit moves a page the whole way the moment a wheel clicks over a notch.
//! Here the notch is taken off the page and handed back as a run of small
//! pixel scrolls that slow down as they arrive: same distance, no jump.
//! Trackpads and smooth wheels already report small steps and never get here.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventFlags, CGScrollEventUnit};
use objc2_foundation::{NSPoint, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use objc2_web_kit::WKWebView;
use std::cell::RefCell;
use std::time::Instant;

/// What WebKit scrolls for one line of wheel movement.
const LINE: f64 = 40.0;
/// Time to cover about two thirds of what is left, in seconds.
const EASE: f64 = 0.06;

struct Glide {
    web: Retained<WKWebView>,
    /// Pixels still to go.
    left: (f64, f64),
    /// Where the pointer is, in window coordinates, and the keys held.
    at: NSPoint,
    flags: NSEventModifierFlags,
    last: Instant,
}

thread_local! {
    static GLIDE: RefCell<Option<Glide>> = const { RefCell::new(None) };
}

/// Add a wheel movement (in lines) to the glide over `web`.
pub fn wheel(web: &Retained<WKWebView>, dx: f64, dy: f64, at: NSPoint, flags: NSEventModifierFlags) {
    let start = GLIDE.with_borrow_mut(|slot| {
        let running = slot.is_some();
        let old = slot.take().filter(|g| g.web == *web);
        let (left, last) = old.map(|g| (g.left, g.last)).unwrap_or(((0.0, 0.0), Instant::now()));
        let left = (add(left.0, dx * LINE), add(left.1, dy * LINE));
        *slot = Some(Glide { web: web.clone(), left, at, flags, last });
        !running
    });
    if start {
        let tick = RcBlock::new(|timer: std::ptr::NonNull<NSTimer>| {
            if !step() {
                unsafe { timer.as_ref() }.invalidate();
            }
        });
        // Common modes, so it keeps going while a menu or a drag is tracking.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(1.0 / 120.0, true, &tick);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    }
}

/// Turning the wheel back stops the glide at once instead of fighting it.
fn add(left: f64, more: f64) -> f64 {
    if left * more < 0.0 { more } else { left + more }
}

/// Whole pixels to move after `dt` seconds with `left` to go. Always at least
/// one, so the tail ends rather than crawls.
fn portion(left: f64, dt: f64) -> f64 {
    let px = (left * (1.0 - (-dt / EASE).exp())).round();
    if px == 0.0 && left.abs() >= 0.5 { left.signum() } else { px }
}

/// One frame. False once there is nothing left to do.
fn step() -> bool {
    let next = GLIDE.with_borrow_mut(|slot| {
        let g = slot.as_mut()?;
        let now = Instant::now();
        let dt = (now - g.last).as_secs_f64();
        g.last = now;
        let (x, y) = (portion(g.left.0, dt), portion(g.left.1, dt));
        g.left = (g.left.0 - x, g.left.1 - y);
        if (x == 0.0 && y == 0.0) || g.web.window().is_none() || g.web.isHiddenOrHasHiddenAncestor() {
            *slot = None;
            return None;
        }
        Some((g.web.clone(), x, y, g.at, g.flags))
    });
    // Sent with nothing borrowed: the page may call back into us.
    let Some((web, x, y, at, flags)) = next else { return false };
    if let Some(event) = pixels(x, y, at, flags) {
        web.scrollWheel(&event);
    }
    true
}

/// A pixel-precise scroll event at a point of the window.
fn pixels(x: f64, y: f64, at: NSPoint, flags: NSEventModifierFlags) -> Option<Retained<NSEvent>> {
    let cg = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, y as i32, x as i32, 0)?;
    // The system has already turned ⇧ + wheel sideways; don't do it twice.
    let flags = flags - NSEventModifierFlags::Shift;
    CGEvent::set_flags(Some(&cg), CGEventFlags(flags.0 as u64));
    // The event belongs to no window, so WebKit reads its location as a point
    // in the page's window. Its y axis runs the other way: see where it
    // lands, then move it by the difference.
    let seen = NSEvent::eventWithCGEvent(&cg)?.locationInWindow();
    let was = CGEvent::location(Some(&cg));
    CGEvent::set_location(Some(&cg), CGPoint::new(was.x + at.x - seen.x, was.y - (at.y - seen.y)));
    NSEvent::eventWithCGEvent(&cg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_the_whole_distance_and_stops() {
        for start in [120.0, -120.0, 4.0, 1.0] {
            let (mut left, mut moved, mut frames) = (start, 0.0, 0);
            loop {
                let px = portion(left, 1.0 / 120.0);
                if px == 0.0 {
                    break;
                }
                left -= px;
                moved += px;
                frames += 1;
                assert!(frames < 120, "still going after a second");
            }
            assert_eq!(moved, start);
        }
    }

    #[test]
    fn notches_add_up_and_reversing_starts_over() {
        assert_eq!(add(30.0, 40.0), 70.0);
        assert_eq!(add(30.0, -40.0), -40.0);
    }
}
