//! A page that gets another width stands still while its card slides there.
//!
//! WebKit needs a moment to draw it anew, and until then shows the drawing it
//! has. Each drawing belongs where a page of that width does. Which one is
//! there is looked up right before every frame goes to the screen, so there is
//! none with one of them in the place of another.

use super::*;
use objc2::rc::Weak;
use objc2_core_foundation::{CFRunLoop, CFRunLoopActivity, CFRunLoopObserver, kCFRunLoopCommonModes};
use objc2_quartz_core::{CALayer, CATransaction};

/// For how long after a change drawings may still come in that are not of the
/// width the page has now.
const WATCH: f64 = 0.8;

struct Page {
    web: Weak<WKWebView>,
    /// Where a page of this width belongs, sideways in the window: the one it
    /// has now is the last.
    spots: Vec<(f64, f64)>,
    until: Option<Instant>,
    /// How far from its place the drawing is held now.
    held: f64,
}

thread_local! {
    static PAGES: RefCell<Vec<Page>> = const { RefCell::new(Vec::new()) };
    static LOOKS: Cell<bool> = const { Cell::new(false) };
}

/// The layer WebKit clips its drawing with.
pub(super) fn host(web: &WKWebView) -> Option<Retained<CALayer>> {
    unsafe { web.layer()?.sublayers() }?.firstObject()
}

/// How wide the page is drawn at present. (`None`: not to be seen from here, as
/// before macOS had its layers in this process.)
fn drawn(web: &WKWebView) -> Option<f64> {
    let mut layer = host(web)?;
    for _ in 0..6 {
        layer = unsafe { layer.sublayers() }?.firstObject()?;
        let w = layer.bounds().size.width;
        if w > 0.0 {
            return Some(w);
        }
    }
    None
}

impl Page {
    /// Hold the drawing that is there where it belongs. False once that is
    /// over.
    fn look(&mut self) -> bool {
        let Some(until) = self.until else { return false };
        let Some(web) = self.web.load() else { return false };
        let Some(layer) = web.layer() else { return false };
        let goes_on = Instant::now() < until;
        let here = self.spots.last().map_or(0.0, |s| s.1);
        let there = drawn(&web).filter(|_| goes_on).and_then(|w| self.spots.iter().rev().find(|s| (s.0 - w).abs() < 1.0)).map_or(here, |s| s.1);
        let held = there - here;
        let key = ns_string!("dim-hold");
        if held != self.held {
            self.held = held;
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            if held == 0.0 {
                layer.removeAnimationForKey(key);
            } else {
                let hold = motion::ease("transform.translation.x", held, held);
                hold.setAdditive(true);
                hold.setDuration(WATCH * 2.0);
                layer.addAnimation_forKey(&hold, Some(key));
            }
            CATransaction::commit();
        }
        if !goes_on {
            self.until = None;
            self.spots.drain(..self.spots.len().saturating_sub(1));
            clip(&web, true);
        }
        goes_on
    }
}

/// A drawing wider than the page is by now is not to be cut: the card does that.
fn clip(web: &WKWebView, on: bool) {
    let Some(host) = host(web).filter(|h| h.masksToBounds() != on) else { return };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    host.setMasksToBounds(on);
    CATransaction::commit();
}

fn with<R>(web: &WKWebView, f: impl FnOnce(&mut Page) -> R) -> R {
    PAGES.with_borrow_mut(|pages| {
        pages.retain(|p| p.web.load().is_some());
        let i = pages.iter().position(|p| p.web.load().is_some_and(|w| std::ptr::eq(&*w, web))).unwrap_or_else(|| {
            pages.push(Page { web: Weak::from_retained(&objc2::Message::retain(web)), spots: Vec::new(), until: None, held: 0.0 });
            pages.len() - 1
        });
        f(&mut pages[i])
    })
}

/// The page is as wide as `w` at `x`, without a way there.
pub(super) fn stands(web: &WKWebView, w: f64, x: f64) {
    with(web, |p| {
        if p.until.is_some() {
            p.until = Some(Instant::now());
            p.look();
        }
        p.spots = vec![(w, x)];
    });
}

/// It is on its way there, from `from` if that is not known. False if this
/// cannot be done here.
pub(super) fn moves(web: &WKWebView, w: f64, x: f64, from: f64) -> bool {
    let Some(now) = drawn(web) else { return false };
    with(web, |p| {
        if p.spots.is_empty() {
            p.spots.push((now, from));
        }
        p.spots.retain(|s| s.0 != w);
        p.spots.push((w, x));
        p.until = Some(Instant::now() + Duration::from_secs_f64(WATCH));
        // (Its place is another now, so what is held is to be told anew.)
        p.held = f64::NAN;
        clip(web, false);
        p.look();
    });
    watch();
    true
}

/// For tests: is a drawing held, or could one be?
pub(super) fn holds() -> bool {
    PAGES.with_borrow(|pages| pages.iter().any(|p| p.until.is_some() || p.held != 0.0 || p.web.load().and_then(|w| host(&w)).is_some_and(|h| !h.masksToBounds())))
}

/// Look right before Core Animation hands over a frame, which it does at the
/// end of each turn of the run loop.
fn watch() {
    if LOOKS.replace(true) {
        return;
    }
    let block = block2::RcBlock::new(|me: *mut CFRunLoopObserver, _: CFRunLoopActivity| {
        let any = PAGES.with_borrow_mut(|pages| pages.iter_mut().filter_map(|p| p.look().then_some(())).count() > 0);
        if !any && let Some(me) = unsafe { me.as_ref() } {
            LOOKS.set(false);
            me.invalidate();
        }
    });
    // (Core Animation's own comes at 2 000 000.)
    let when = CFRunLoopActivity::BeforeWaiting | CFRunLoopActivity::Exit;
    let observer = unsafe { CFRunLoopObserver::with_handler(None, when.0, true, 1_999_000, Some(&block)) };
    match (CFRunLoop::main(), observer) {
        (Some(main), Some(observer)) => main.add_observer(Some(&observer), unsafe { kCFRunLoopCommonModes }),
        _ => LOOKS.set(false),
    }
}
