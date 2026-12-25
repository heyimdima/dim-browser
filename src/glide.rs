//! Smooth scrolling for plain mouse wheels.
//!
//! WebKit moves a page the whole way the moment a wheel clicks over a notch.
//! Here the notch is taken off the page and handed back as a run of small
//! pixel scrolls, one a frame, that slow down as they arrive: same distance,
//! no jump. Trackpads and smooth wheels already report small steps and never
//! get here.
//!
//! A page that does something of its own with the wheel (turns a slide, zooms
//! a map) must see one event a notch, not a run of them. `wheel.js` runs in
//! every page and says what would come of the wheel under the pointer; if
//! that is anything but plain scrolling, the notch goes through untouched.
//! Nobody waits for it: the first step is on its way before the page is asked,
//! and if the answer is no, that step was the notch.

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventFlags, CGScrollEventUnit};
use objc2_foundation::{NSNumber, NSPoint, NSRunLoop, NSRunLoopCommonModes, NSString, ns_string};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink, CAFrameRateRange};
use objc2_web_kit::*;
use std::cell::{Cell, OnceCell, RefCell};

/// What WebKit scrolls for one line of wheel movement.
const LINE: f64 = 40.0;
/// Time to cover about two thirds of what is left, in seconds.
const EASE: f64 = 0.06;
/// How many frames to wait for what a page has to say, the first time.
const PATIENCE: u32 = 3;
/// The same under test, where a dozen programs at once make pages slow to
/// answer: that they are listened to is what counts there, not how soon.
const TEST_PATIENCE: u32 = 60;

struct Glide {
    web: Retained<WKWebView>,
    /// Pixels still to go.
    left: (f64, f64),
    /// Where the pointer is, in window coordinates, and the keys held.
    at: NSPoint,
    flags: NSEventModifierFlags,
    /// The time up to which the page has been moved.
    last: f64,
    /// Pixels gone, in all and in the first step, and how many there is room
    /// for: at the end of a box the rest would move the page round it.
    gone: f64,
    first: f64,
    room: f64,
    /// Frames to hold still for, until the page has said it only scrolls.
    wait: u32,
    link: Retained<CADisplayLink>,
}

/// What a page said about the spot under the pointer.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Spot {
    /// It takes the wheel itself.
    whole: bool,
    across: bool,
    down: bool,
}

// The bits of `wheel.js`.
const WHOLE: u32 = 1;
const ACROSS: u32 = 2;
const DOWN: u32 = 4;
const TURNED: u32 = 8;
const FRESH: u32 = 16;
/// Times how far what is under the pointer can go, if something is round it.
const ROOM: u32 = 32;

thread_local! {
    static GLIDE: RefCell<Option<Glide>> = const { RefCell::new(None) };
    /// The last word from a page, and which one (by address: only compared).
    static SPOT: Cell<Option<(*const WKWebView, Spot)>> = const { Cell::new(None) };
    /// A plain wheel was turned since Dim started.
    static MOUSE: Cell<bool> = const { Cell::new(false) };
    static EAR: OnceCell<Retained<Ear>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; Ear has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimWheelEar"]
    struct Ear;

    unsafe impl NSObjectProtocol for Ear {}

    unsafe impl WKScriptMessageHandlerWithReply for Ear {
        #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
        fn heard(&self, _c: &WKUserContentController, message: &WKScriptMessage, reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>) {
            let word = unsafe { message.body() }.downcast::<NSNumber>().map(|n| n.intValue()).unwrap_or(0);
            if let Some(web) = unsafe { message.webView() } {
                match u32::try_from(word) {
                    Ok(word) => heard(&web, word),
                    // The user did something in it.
                    Err(_) => crate::app::dispatch(crate::app::Event::Touched(Retained::as_ptr(&web) as usize)),
                }
            }
            let mouse = NSNumber::new_bool(MOUSE.get());
            reply.call((Retained::as_ptr(&mouse) as *mut AnyObject, std::ptr::null_mut()));
        }
    }

    impl Ear {
        #[unsafe(method(tick:))]
        fn tick(&self, link: &CADisplayLink) {
            step(link.targetTimestamp());
        }
    }
);

fn ear(mtm: MainThreadMarker) -> Retained<Ear> {
    EAR.with(|e| e.get_or_init(|| unsafe { msg_send![Ear::alloc(mtm), init] }).clone())
}

/// Where Dim's own scripts run in a page, which neither sees nor hears them.
pub fn world(mtm: MainThreadMarker) -> Retained<WKContentWorld> {
    unsafe { WKContentWorld::worldWithName(ns_string!("dim-wheel"), mtm) }
}

/// Have the pages of this controller say what the wheel does in them.
pub fn listen(controller: &WKUserContentController, mtm: MainThreadMarker) {
    unsafe {
        let world = world(mtm);
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(mtm),
            &NSString::from_str(include_str!("wheel.js")),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
            &world,
        );
        controller.addUserScript(&script);
        controller.addScriptMessageHandlerWithReply_contentWorld_name(ProtocolObject::from_ref(&*ear(mtm)), &world, ns_string!("wheel"));
    }
}

/// A page has something to say.
fn heard(web: &WKWebView, word: u32) {
    let page = web as *const WKWebView;
    if word & FRESH != 0 {
        // Another document: whatever was known of the last one is void.
        if SPOT.get().is_some_and(|(p, _)| p == page) {
            SPOT.set(None);
        }
        return;
    }
    let spot = Spot { whole: word & WHOLE != 0, across: word & ACROSS != 0, down: word & DOWN != 0 };
    SPOT.set(Some((page, spot)));
    if word & TURNED == 0 {
        return;
    }
    GLIDE.with_borrow_mut(|slot| {
        let Some(g) = slot.as_mut().filter(|g| std::ptr::eq(&*g.web, web)) else { return };
        g.wait = 0;
        if word >= ROOM {
            // Counted from where the first step, which it answers, had led.
            g.room = g.first + (word / ROOM) as f64 * unsafe { web.pageZoom() * web.magnification() };
            g.fit();
        }
        if spot.whole || !spot.across {
            g.left.0 = 0.0;
        }
        if spot.whole || !spot.down {
            g.left.1 = 0.0;
        }
    });
}

/// Take a wheel movement (in lines) over `web` and glide there. False if the
/// page should have it as it is.
pub fn wheel(web: &Retained<WKWebView>, dx: f64, dy: f64, at: NSPoint, flags: NSEventModifierFlags) -> bool {
    MOUSE.set(true);
    let spot = SPOT.get().filter(|(p, _)| *p == Retained::as_ptr(web)).map(|(_, s)| s);
    if spot.is_some_and(|s| s.whole || !((dx != 0.0 && s.across) || (dy != 0.0 && s.down))) {
        stop();
        return false;
    }
    let other = GLIDE.with_borrow(|slot| slot.as_ref().is_some_and(|g| g.web != *web));
    if other {
        stop();
    }
    let now = CACurrentMediaTime();
    let first = GLIDE.with_borrow_mut(|slot| {
        if let Some(g) = slot {
            g.left = (add(g.left.0, dx * LINE), add(g.left.1, dy * LINE));
            (g.at, g.flags) = (at, flags);
            if (dx * LINE, dy * LINE) == g.left {
                // Turned back: what was said of the room was the other way.
                g.room = f64::INFINITY;
            }
            g.fit();
            return None;
        }
        // On the display the page is on, wherever it goes, and not at all
        // while it cannot be seen.
        let ear = ear(web.mtm());
        let link = unsafe { web.displayLinkWithTarget_selector(&ear, sel!(tick:)) };
        let top = web.window().and_then(|w| w.screen()).map_or(60, |s| s.maximumFramesPerSecond()) as f32;
        link.setPreferredFrameRateRange(CAFrameRateRange { minimum: top.min(60.0), maximum: top, preferred: top });
        // Common modes, so it keeps going while a menu or a drag is tracking.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::currentRunLoop(), NSRunLoopCommonModes) };
        let wait = match spot {
            Some(_) => 0,
            None if std::env::var_os("DIM_TEST").is_some() => TEST_PATIENCE,
            None => PATIENCE,
        };
        *slot = Some(Glide { web: web.clone(), left: (dx * LINE, dy * LINE), at, flags, gone: 0.0, first: 0.0, room: f64::INFINITY, last: now, wait: 0, link });
        Some((1.0 / top as f64, wait))
    });
    // The first step is not left for the next frame to take.
    if let Some((frame, wait)) = first {
        step(now + frame);
        GLIDE.with_borrow_mut(|slot| slot.iter_mut().for_each(|g| (g.first, g.wait) = (g.gone, wait)));
    }
    true
}

fn stop() {
    if let Some(g) = GLIDE.take() {
        g.link.invalidate();
    }
}

impl Glide {
    /// Go no further than there is room for.
    fn fit(&mut self) {
        let most = (self.room - self.gone).max(0.0);
        self.left = (self.left.0.clamp(-most, most), self.left.1.clamp(-most, most));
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

/// One frame: move to where the page should be at `now`.
fn step(now: f64) {
    let next = GLIDE.with_borrow_mut(|slot| {
        let g = slot.as_mut()?;
        if g.wait > 0 {
            g.wait -= 1;
            g.last = now;
            return Some(None);
        }
        let dt = now - g.last;
        if dt <= 0.0 {
            return Some(None);
        }
        g.last = now;
        let (x, y) = (portion(g.left.0, dt), portion(g.left.1, dt));
        g.left = (g.left.0 - x, g.left.1 - y);
        g.gone += x.abs().max(y.abs());
        if (x == 0.0 && y == 0.0) || g.web.window().is_none() || g.web.isHiddenOrHasHiddenAncestor() {
            return None;
        }
        Some(Some((g.web.clone(), x, y, g.at, g.flags)))
    });
    // Sent with nothing borrowed: the page may call back into us.
    match next {
        None => stop(),
        Some(None) => {}
        Some(Some((web, x, y, at, flags))) => {
            if let Some(event) = event(CGScrollEventUnit::Pixel, x, y, at, flags) {
                web.scrollWheel(&event);
            }
        }
    }
}

/// A scroll event at a point of the window.
pub fn event(unit: CGScrollEventUnit, x: f64, y: f64, at: NSPoint, flags: NSEventModifierFlags) -> Option<Retained<NSEvent>> {
    let cg = CGEvent::new_scroll_wheel_event2(None, unit, 2, y as i32, x as i32, 0)?;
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
        for (start, rate) in [120.0, -120.0, 4.0, 1.0].into_iter().flat_map(|d| [60.0, 90.0, 120.0].map(|r| (d, r))) {
            let (mut left, mut moved, mut frames) = (start, 0.0, 0);
            loop {
                let px = portion(left, 1.0 / rate);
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
