//! The panels that open out of the bars: a space's, downloads, extensions.
//!
//! A drawer is a piece of its bar, not something over the page: the page (and
//! what else is there) is cut away in its shape, so what shows behind the
//! controls is the window's own ink, without a seam.

use super::*;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGMutablePath;
use objc2_quartz_core::{CAShapeLayer, CATransaction};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Panel {
    /// Of the space in this place, down from the bars at the top.
    Space(usize),
    /// Up from the status line.
    Downloads,
    Extensions,
}

pub(super) struct Drawer {
    view: Retained<DimView>,
    line: Retained<CAShapeLayer>,
    /// What cuts it out of the page and the sidebar.
    cuts: [Retained<CAShapeLayer>; 3],
    open: Cell<Option<Panel>>,
    size: Cell<NSSize>,
    /// How tall it may be; known from the last layout.
    room: Cell<f64>,
}

/// How round its free corners are. (Where it leaves the bar it is as round as
/// the page.)
const ROUND: f64 = 12.0;

/// It takes the whole width of a page of which less than this would be left
/// beside it.
const SLIVER: f64 = 40.0;

thread_local! {
    /// The windows with an open one, so that keys are only looked at then.
    static OPEN: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

/// See a press or a key before AppKit hands it out. True if it was Escape,
/// closing a drawer, and nobody else's.
pub(super) fn watch(ev: &NSEvent) -> bool {
    let number = ev.windowNumber();
    if ev.r#type() != NSEventType::KeyDown {
        dispatch_to(Some(number), Event::Pressed(number, ev.locationInWindow()));
        return false;
    }
    let ours = ev.keyCode() == 53 && OPEN.with_borrow(|o| o.contains(&number));
    if ours {
        dispatch_to(Some(number), Event::CloseDrawer);
    }
    ours
}

impl Drawer {
    pub(super) fn new(mtm: MainThreadMarker, root: &NSView) -> Self {
        let view = DimView::new(mtm, Role::None, 0);
        view.setHidden(true);
        view.setWantsLayer(true);
        let line = CAShapeLayer::new();
        line.setFillColor(None);
        line.setLineWidth(1.0);
        if let Some(l) = view.layer() {
            l.addSublayer(&line);
        }
        root.addSubview(&view);
        let cuts = [(); 3].map(|_| {
            let cut = CAShapeLayer::new();
            cut.setFillRule(unsafe { objc2_quartz_core::kCAFillRuleEvenOdd });
            cut
        });
        Drawer { view, line, cuts, open: Cell::new(None), size: Cell::new(NSSize::ZERO), room: Cell::new(0.0) }
    }

    pub(super) fn is(&self, panel: Panel) -> bool {
        self.open.get() == Some(panel)
    }

    pub(super) fn open(&self) -> Option<Panel> {
        self.open.get()
    }
}

/// Where a drawer is, in the window.
struct Place {
    /// Without the curves at its foot.
    body: NSRect,
    /// It hangs from the bar above, or stands on the one below.
    hangs: bool,
    /// Its right side is the page's: no edge there, it runs into the margin.
    flush: bool,
    /// So is its left side: the page is hardly wider.
    full: bool,
}

impl Place {
    /// Its outline, from the bar round and back to the bar, `o` further in,
    /// with every point put through `at`. For filling it is closed, `into`
    /// the bar.
    fn outline(&self, o: f64, into: Option<f64>, at: impl Fn(f64, f64) -> (f64, f64)) -> CFRetained<CGMutablePath> {
        let b = self.body;
        let (l, r) = (b.origin.x + o, b.origin.x + b.size.width - o);
        // Going away from the bar is down here, whichever bar it is.
        let (foot, out) = if self.hangs { (b.origin.y, 1.0) } else { (b.origin.y + b.size.height, -1.0) };
        let y = |d: f64| foot + out * d;
        let end = b.size.height - o;
        let path = CGMutablePath::new();
        let p = Some(&*path);
        let none = std::ptr::null();
        let line = |x: f64, d: f64| { let (x, y) = at(x, y(d)); unsafe { CGMutablePath::add_line_to_point(p, none, x, y) } };
        // A quarter circle: straight out of the first point towards the
        // corner, and into the second from there.
        let turn = |x0: f64, d0: f64, cx: f64, cd: f64, x1: f64, d1: f64| {
            let k = 0.5523;
            let (ax, ay) = at(x0 + (cx - x0) * k, y(d0 + (cd - d0) * k));
            let (bx, by) = at(x1 + (cx - x1) * k, y(d1 + (cd - d1) * k));
            let (x, y) = at(x1, y(d1));
            unsafe { CGMutablePath::add_curve_to_point(p, none, ax, ay, bx, by, x, y) };
        };
        let (c, e) = (PAGE_RADIUS, ROUND - o);
        let start = |x: f64, d: f64| { let (x, y) = at(x, y(d)); unsafe { CGMutablePath::move_to_point(p, none, x, y) } };
        if self.full {
            start(l, end + c);
            turn(l, end + c, l, end, b.origin.x + c, end);
        } else {
            start(l - c, o);
            turn(l - c, o, l, o, l, o + c);
            line(l, end - e);
            turn(l, end - e, l, end, l + e, end);
        }
        if self.flush {
            // Round the page's own corner and off along the margin.
            let r = b.origin.x + b.size.width;
            line(r - c, end);
            turn(r - c, end, r - o, end, r - o, end + c);
            if let Some(i) = into {
                line(r + i, end + c);
                line(r + i, -i);
            }
        } else {
            line(r - e, end);
            turn(r - e, end, r, end, r, end - e);
            line(r, o + c);
            turn(r, o + c, r, o, r + c, o);
            if let Some(i) = into {
                line(r + c, -i);
            }
        }
        if let Some(i) = into {
            if self.full {
                line(b.origin.x - i, -i);
                line(b.origin.x - i, end + c);
            } else {
                line(l - c, -i);
            }
            CGMutablePath::close_subpath(p);
        }
        path
    }
}

/// Whether a page follows the pointer: under a drawer it would light up its
/// links and change the cursor.
fn heed_pointer(web: Option<&WKWebView>, on: bool) {
    if let Some(web) = web.filter(|w| w.respondsToSelector(sel!(_setIgnoresMouseMoveEvents:))) {
        let _: () = unsafe { msg_send![web, _setIgnoresMouseMoveEvents: !on] };
    }
}

impl App {
    pub(super) fn toggle_drawer(&mut self, panel: Panel) {
        let was = self.w.drawer.open();
        self.close_drawer();
        if was == Some(panel) {
            return;
        }
        self.finish_naming(true);
        self.close_palette();
        if self.painting_here() && !self.tour_pouring() {
            self.close_ink();
        }
        let d = &self.w.drawer;
        d.open.set(Some(panel));
        OPEN.with_borrow_mut(|o| o.push(self.w.id));
        let content: &NSView = match panel {
            Panel::Space(_) => &self.w.space_panel.list,
            Panel::Downloads => &self.w.dl.panel,
            Panel::Extensions => &self.w.ext_panel.panel,
        };
        d.view.addSubview(content);
        if matches!(panel, Panel::Space(_)) {
            // It would run across.
            self.w.progress.setHidden(true);
        }
        d.room.set(self.room());
        self.fill_drawer();
        self.light_anchor();
    }

    pub(super) fn close_drawer(&self) {
        let d = &self.w.drawer;
        if d.open.take().is_none() {
            return;
        }
        OPEN.with_borrow_mut(|o| o.retain(|id| *id != self.w.id));
        for v in d.view.subviews().iter() {
            v.removeFromSuperview();
        }
        d.view.setHidden(true);
        for v in [&*self.w.content as &NSView, &self.w.aside, &self.w.sidebar] {
            if let Some(l) = v.layer() {
                unsafe { l.setMask(None) };
            }
        }
        for tab in &self.w.tabs {
            heed_pointer(tab.web.as_deref(), true);
        }
        self.veil_shape();
        self.light_anchor();
    }

    /// How tall one can be: a little of the page always shows.
    pub(super) fn room(&self) -> f64 {
        self.w.root.bounds().size.height - STATUS_H - self.w.content.frame().origin.y - PAGE_GAP
    }

    /// Part of every layout.
    pub(super) fn layout_drawer(&mut self) {
        let room = self.room();
        if self.w.drawer.open().is_some() && self.w.drawer.room.replace(room) != room {
            return self.fill_drawer();
        }
        self.place_drawer();
    }

    /// Bring what is in the open one up to date.
    pub(super) fn fill_drawer(&mut self) {
        match self.w.drawer.open() {
            Some(Panel::Space(i)) => self.fill_space_panel(i),
            Some(Panel::Downloads) => self.fill_downloads(),
            Some(Panel::Extensions) => self.fill_ext_panel(),
            None => {}
        }
    }

    /// What it opened from stays lit while it is open.
    pub(super) fn light_anchor(&self) {
        let lit = |on: bool| self.wash(if on { 0.18 } else { 0.0 });
        set_bg(&self.w.dl.button, &lit(self.w.drawer.is(Panel::Downloads)));
        set_bg(&self.w.ext_all.0, &lit(self.w.drawer.is(Panel::Extensions)));
        self.layout_spaces();
    }

    /// The control it opened from, in the window.
    fn anchor(&self, panel: Panel) -> Option<NSRect> {
        let (bar, view): (&NSView, &NSView) = match panel {
            Panel::Space(i) => (&self.w.spacebar, &self.w.space_chips.get(i)?.chip),
            Panel::Downloads => (&self.w.status, &self.w.dl.button),
            Panel::Extensions => (&self.w.status, &self.w.ext_all.0),
        };
        let (b, f) = (bar.frame(), view.frame());
        (!bar.isHidden()).then(|| rect(b.origin.x + f.origin.x, b.origin.y + f.origin.y, f.size.width, f.size.height))
    }

    /// What is in the drawer is this large now.
    pub(super) fn size_drawer(&self, size: NSSize) {
        self.w.drawer.size.set(size);
        self.place_drawer();
    }

    fn drawer_place(&self) -> Option<Place> {
        let d = &self.w.drawer;
        let panel = d.open()?;
        let anchor = self.anchor(panel)?;
        let (all, size, c) = (self.w.root.bounds().size, d.size.get(), PAGE_RADIUS);
        let (page, page_right) = (self.w.content.frame(), all.width - PAGE_GAP);
        let middle = anchor.origin.x + anchor.size.width / 2.0;
        let mut x = (middle - size.width / 2.0).round().max(PAGE_GAP + 2.0 * c);
        // Not half over the sidebar, if what it hangs from is not.
        let clear = page.origin.x + 2.0 * c;
        if middle > page.origin.x && clear + size.width <= page_right {
            x = x.max(clear);
        }
        let flush = x + size.width + 2.0 * c > page_right;
        if flush {
            x = page_right - size.width;
        }
        let hangs = matches!(panel, Panel::Space(_));
        let y = if hangs { page.origin.y } else { all.height - STATUS_H - size.height };
        let full = flush && x > page.origin.x && x - page.origin.x < SLIVER;
        if full {
            x = page.origin.x;
        }
        Some(Place { body: rect(x, y, if full { page_right - x } else { size.width }, size.height), hangs, flush, full })
    }

    /// Its shape over the page, where the ink needs calming under its words
    /// though the page lets it through. `at` as in `Place::outline`.
    pub(super) fn drawer_shape(&self, at: impl Fn(f64, f64) -> (f64, f64)) -> Option<CFRetained<CGMutablePath>> {
        self.drawer_place().map(|p| p.outline(0.0, Some(0.0), at))
    }

    /// Put it where it belongs, and cut away what is there.
    fn place_drawer(&self) {
        let d = &self.w.drawer;
        if d.open().is_none() {
            return;
        }
        // A sliding sidebar would leave it behind.
        let Some(place) = self.drawer_place().filter(|_| !self.in_motion) else { return self.close_drawer() };
        let (size, c, inner) = (place.body.size, PAGE_RADIUS, d.size.get().width);
        let (x, y) = (place.body.origin.x, place.body.origin.y);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let origin = NSPoint::new(x - c, y);
        d.view.setFrame(rect(origin.x, origin.y, size.width + 2.0 * c, size.height));
        d.view.setHidden(false);
        for v in d.view.subviews().iter() {
            v.setFrame(rect(c + size.width - inner, 0.0, inner, size.height));
        }
        d.line.setPath(Some(&place.outline(0.5, None, |px, py| (px - origin.x, py - origin.y))));
        d.line.setStrokeColor(Some(&white(0.08).CGColor()));
        let name = unsafe { if self.w.ink.tone == Some(true) { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
        d.view.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        for (v, cut) in [&*self.w.content as &NSView, &self.w.aside, &self.w.sidebar].into_iter().zip(&d.cuts) {
            let f = v.frame();
            let flipped = v.isFlipped();
            let at = |px: f64, py: f64| (px - f.origin.x, if flipped { py - f.origin.y } else { f.size.height - (py - f.origin.y) });
            let path = CGMutablePath::new();
            unsafe {
                CGMutablePath::add_rect(Some(&path), std::ptr::null(), rect(0.0, 0.0, f.size.width, f.size.height));
                CGMutablePath::add_path(Some(&path), std::ptr::null(), Some(&place.outline(0.0, Some(1.0), at)));
            }
            cut.setFrame(rect(0.0, 0.0, f.size.width, f.size.height));
            cut.setPath(Some(&path));
            if let Some(l) = v.layer() {
                unsafe { l.setMask(Some(cut)) };
            }
        }
        CATransaction::commit();
        for i in self.on_screen() {
            heed_pointer(self.w.tabs[i].web.as_deref(), false);
        }
        self.veil_shape();
    }

    /// The mouse went down at a point of this window (none: of another, or
    /// Escape was pressed). Anywhere but in the drawer that closes it; on
    /// what it opened from, the click itself does.
    pub(super) fn press_past_drawer(&self, at: Option<NSPoint>) {
        let Some(panel) = self.w.drawer.open() else { return };
        let within = |r: NSRect, p: NSPoint| p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height;
        let near = [Some(self.w.drawer.view.frame()), self.anchor(panel)];
        let at = at.map(|p| self.w.root.convertPoint_fromView(p, None));
        if !at.is_some_and(|p| near.into_iter().flatten().any(|r| within(r, p))) {
            self.close_drawer();
        }
    }

    /// For tests: where it is.
    pub(super) fn drawer_frame(&self) -> Option<[f64; 4]> {
        self.drawer_place().map(|p| [p.body.origin.x, p.body.origin.y, p.body.size.width, p.body.size.height])
    }

    /// For tests: what is wrong with it, if anything.
    pub(super) fn drawer_fault(&self) -> Option<String> {
        let (d, all) = (&self.w.drawer, self.w.root.bounds().size);
        let f = d.view.frame();
        let cut = self.w.content.layer().is_some_and(|l| l.mask().is_some());
        let open = d.open().is_some();
        if open == d.view.isHidden() || cut != open {
            return Some(format!("drawer {:?} hidden {} cut {cut}", d.open(), d.view.isHidden()));
        }
        (open && (f.origin.x < 0.0 || f.origin.y < 0.0 || f.origin.x + f.size.width > all.width + 0.5 || f.origin.y + f.size.height > all.height)).then(|| format!("drawer {:?} outside the window", d.open()))
    }
}
