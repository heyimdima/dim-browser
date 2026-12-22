//! Ink themes in the window: showing a space's picture behind the chrome,
//! the panel for painting it, and keeping it on disk.

use super::*;
use crate::ink::{self, Studio};
use objc2::{DefinedClass, define_class};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGImage, CGMutablePath};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange, CALayer, CAShapeLayer, CATransaction, CATransform3D, NSValueCATransform3DAdditions};
use std::path::{Path, PathBuf};

/// A space's ink, in `spaces.json`. The pictures are `ink/<id>.jpg` (as seen)
/// and `ink/<id>.png` (the ink itself, to wet it again), beside that file.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InkDef {
    id: u64,
    /// Bright enough for dark text.
    day: bool,
    grain: f64,
    texture: usize,
    #[serde(default = "middle")]
    light: f64,
    /// How much of it shows round the page: 0 is a trace, 1 all of it.
    #[serde(default = "full")]
    opacity: f64,
}

fn middle() -> f64 {
    0.5
}

fn full() -> f64 {
    1.0
}

pub enum Ink {
    /// The pointer on the sheet, in window points from the top left.
    Down(f64, f64),
    Move(f64, f64),
    Up,
    Tick,
    Knob(usize, f64),
    Dye(usize),
    /// The next texture.
    Texture,
    Undo,
    Close,
}

// Tags of the panel's buttons and switches (the Settings window's are lower).
pub const FIRST_TAG: isize = 900;
const UNDO: isize = 900;
const FRESH: isize = 901;
const LUCKY: isize = 902;
const DONE: isize = 905;

// What `Ink::Knob` turns.
const FLOW: usize = 0;
const SIZE: usize = 1;
const GRAIN: usize = 2;
const LIGHT: usize = 3;
const OPACITY: usize = 4;
/// Dots round a dial, and so clicks felt while turning it.
const DOTS: usize = 27;

const PANEL_W: f64 = 328.0;
const PANEL_H: f64 = 384.0;
/// The big drop: its smallest radius, how much it can grow, and the ring
/// round it that shows how wet the ink is.
const DROP_R: f64 = 17.0;
const DROP_GROW: f64 = 25.0;
const RING_R: f64 = 52.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Pad,
    /// A dial; `arg` is what it turns.
    Knob,
    /// The big drop: pull its edge to size it.
    Drop,
    /// One of the inks round it.
    Dye,
    Button,
}

pub struct InkIvars {
    kind: Kind,
    arg: usize,
    value: Cell<f64>,
    /// Angle of the pointer round a knob while it is turned, and the value
    /// it asks for (which may run a little past the ends).
    turn: Cell<(f64, f64)>,
    /// The big drop's ink, or a dial's texture; and how wet the sheet is.
    look: Cell<(usize, f64)>,
    /// Chosen (an ink), usable (a button), and under the pointer.
    on: Cell<bool>,
    hover: Cell<bool>,
    area: RefCell<Option<Retained<NSTrackingArea>>>,
}

define_class!(
    // SAFETY: NSView allows subclassing; InkView has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimInkView"]
    #[ivars = InkIvars]
    pub struct InkView;

    impl InkView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.ivars().kind == Kind::Pad
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            match self.ivars().kind {
                Kind::Pad => self.send(Ink::Down(p.x, p.y)),
                Kind::Dye => self.send(Ink::Dye(self.ivars().arg)),
                Kind::Button if self.ivars().on.get() => dispatch_to(self.window().map(|w| w.windowNumber()), Event::Setting(self.ivars().arg as isize)),
                Kind::Button => {}
                Kind::Drop => self.pull(p),
                Kind::Knob => {
                    self.ivars().turn.set((self.angle(p), self.ivars().value.get()));
                    self.ivars().on.set(false);
                }
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            match self.ivars().kind {
                Kind::Pad => self.send(Ink::Move(p.x, p.y)),
                Kind::Knob => {
                    // The value follows the pointer round, like a real knob.
                    let (was, value) = self.ivars().turn.get();
                    let now = self.angle(p);
                    let d = (now - was + 540.0).rem_euclid(360.0) - 180.0;
                    let value = (value + d / 280.0).clamp(-0.15, 1.15);
                    self.ivars().turn.set((now, value));
                    // From here it is a turn, not a click.
                    self.ivars().on.set(true);
                    self.send(Ink::Knob(self.ivars().arg, value.clamp(0.0, 1.0)));
                }
                Kind::Drop => self.pull(p),
                Kind::Dye | Kind::Button => {}
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            match self.ivars().kind {
                Kind::Pad => self.send(Ink::Up),
                Kind::Knob if !self.ivars().on.get() && self.ivars().arg == GRAIN => self.send(Ink::Texture),
                _ => {}
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            // Only while fingers move it: coasting on would overshoot.
            if matches!(self.ivars().kind, Kind::Knob | Kind::Drop) && event.momentumPhase().is_empty() {
                let step = event.scrollingDeltaY() * if event.hasPreciseScrollingDeltas() { 0.003 } else { 0.02 };
                self.send(Ink::Knob(self.ivars().arg, (self.ivars().value.get() + step).clamp(0.0, 1.0)));
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == 53 {
                self.send(Ink::Close);
            } else {
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        // ⌘Z while painting takes back the last pour or stir.
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            let plain = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
            let z = event.charactersIgnoringModifiers().is_some_and(|c| c.to_string() == "z");
            if self.ivars().kind == Kind::Pad && z && plain == NSEventModifierFlags::Command {
                self.send(Ink::Undo);
                true
            } else {
                unsafe { msg_send![super(self), performKeyEquivalent: event] }
            }
        }

        #[unsafe(method(inkTick:))]
        fn tick(&self, _link: &CADisplayLink) {
            self.send(Ink::Tick);
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            match self.ivars().kind {
                Kind::Pad => {}
                Kind::Knob => self.draw_knob(),
                Kind::Drop => self.draw_drop(),
                Kind::Dye => self.draw_dye(),
                Kind::Button => self.draw_button(),
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hover.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hover.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if self.ivars().kind == Kind::Pad || self.ivars().area.borrow().is_some() {
                return;
            }
            let how = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), rect(0.0, 0.0, 0.0, 0.0), how, Some(self), None) };
            self.addTrackingArea(&area);
            *self.ivars().area.borrow_mut() = Some(area);
        }
    }
);

impl InkView {
    fn new(mtm: MainThreadMarker, kind: Kind, arg: usize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(InkIvars { kind, arg, value: Cell::new(0.0), turn: Cell::new((0.0, 0.0)), look: Cell::new((0, 0.0)), on: Cell::new(true), hover: Cell::new(false), area: RefCell::new(None) });
        let v: Retained<Self> = unsafe { msg_send![super(this), init] };
        v.setWantsLayer(true);
        v
    }

    fn send(&self, ev: Ink) {
        dispatch_to(self.window().map(|w| w.windowNumber()), Event::Ink(ev));
    }

    fn angle(&self, p: NSPoint) -> f64 {
        let s = self.bounds().size;
        (p.y - s.height / 2.0).atan2(p.x - s.width / 2.0).to_degrees()
    }

    /// Size the big drop by where its edge is pulled to.
    fn pull(&self, p: NSPoint) {
        let s = self.bounds().size;
        let far = (p.x - s.width / 2.0).hypot(p.y - s.height / 2.0);
        self.send(Ink::Knob(SIZE, ((far - DROP_R) / DROP_GROW).clamp(0.0, 1.0)));
    }

    /// Update what it shows, drawing again only if that changed.
    fn show(&self, value: f64, look: (usize, f64), on: bool) {
        let i = self.ivars();
        if i.value.replace(value) != value || i.look.replace(look) != look || i.on.replace(on) != on {
            self.setNeedsDisplay(true);
        }
    }

    fn middle(&self) -> NSPoint {
        let s = self.bounds().size;
        NSPoint::new(s.width / 2.0, s.height / 2.0)
    }

    /// A bead of liquid: lit from the top left, deeper towards its far edge.
    fn bead(c: NSPoint, r: f64, hex: u32) {
        let base = rgb(hex, 1.0);
        let toward = |to: &NSColor, by: f64| base.blendedColorWithFraction_ofColor(by, to).unwrap_or(base.clone());
        let ball = disc(c, r);
        if let Some(g) = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &toward(&white(1.0), 0.12), &toward(&rgb(0, 1.0), 0.22)) {
            g.drawInBezierPath_relativeCenterPosition(&ball, NSPoint::new(-0.35, -0.45));
        }
        white(0.16).setStroke();
        ball.setLineWidth(1.0);
        ball.stroke();
        // The window it reflects, and the light that comes out the far side.
        white(0.8).setFill();
        disc(NSPoint::new(c.x - r * 0.38, c.y - r * 0.44), r * 0.13).fill();
        let glow = NSBezierPath::bezierPath();
        glow.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(c, r * 0.78, 20.0, 75.0);
        glow.setLineWidth(r * 0.09);
        glow.setLineCapStyle(NSLineCapStyle::Round);
        white(0.28).setStroke();
        glow.stroke();
    }

    fn draw_dye(&self) {
        let (c, i) = (self.middle(), self.ivars());
        let r = if i.on.get() { 12.0 } else if i.hover.get() { 11.0 } else { 9.0 };
        Self::bead(c, r, ink::DYES[i.arg]);
        if i.on.get() {
            let halo = disc(c, r + 3.0);
            halo.setLineWidth(1.5);
            white(0.95).setStroke();
            halo.stroke();
        }
    }

    fn draw_drop(&self) {
        let (c, i) = (self.middle(), self.ivars());
        let (dye, wet) = i.look.get();
        let ring = |to: f64, color: &NSColor| {
            let path = NSBezierPath::bezierPath();
            path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(c, RING_R, -90.0, -90.0 + 360.0 * to);
            path.setLineWidth(2.0);
            path.setLineCapStyle(NSLineCapStyle::Round);
            color.setStroke();
            path.stroke();
        };
        ring(1.0, &white(0.1));
        if wet > 0.01 {
            ring(wet, &white(0.9));
        }
        Self::bead(c, DROP_R + DROP_GROW * i.value.get(), ink::DYES[dye]);
    }

    fn draw_knob(&self) {
        let (c, i) = (self.middle(), self.ivars());
        let v = i.value.get();
        let (grain, light, opacity) = (i.arg == GRAIN, i.arg == LIGHT, i.arg == OPACITY);
        // The scale is the setting itself: it ripples as the ink runs more,
        // roughens with the grain, swells with the light, and fills in
        // with the opacity.
        for n in 0..DOTS {
            let t = n as f64 / (DOTS - 1) as f64;
            let a = (130.0 + 280.0 * t).to_radians();
            let odd = ((n * 7919 % 13) as f64 / 6.0 - 1.0) * v;
            let far = 32.0 + if grain { odd * 1.6 } else if light || opacity { 0.0 } else { (n as f64 * 1.15).sin() * 3.4 * v };
            let lit = t <= v + 0.001;
            let size = if lit { 1.7 } else { 1.2 } + if grain && lit { odd * 0.7 } else if light { t * 1.5 - 0.7 } else { 0.0 };
            white(if lit { 1.0 } else { 0.24 }).setFill();
            let dot = NSPoint::new(c.x + a.cos() * far, c.y + a.sin() * far);
            if opacity && lit {
                let size = 1.6 + t * 0.9;
                white(t).setFill();
                disc(dot, size).fill();
                white(1.0).setStroke();
                let rim = disc(dot, size);
                rim.setLineWidth(0.8);
                rim.stroke();
            } else {
                disc(dot, size).fill();
            }
        }
        let r = 22.0;
        let cap = disc(c, r);
        if let Some(g) = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &rgb(0x6A6C78, 1.0), &rgb(0x2A2B33, 1.0)) {
            g.drawInBezierPath_angle(&cap, 90.0);
        }
        // A shallow dish in the top of it.
        let dish = disc(c, r - 3.0);
        if let Some(g) = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &*if light { lamp(v * 0.85) } else { rgb(0x34353F, 1.0) }, &*if light { lamp(v) } else { rgb(0x4C4E5A, 1.0) }) {
            g.drawInBezierPath_angle(&dish, 90.0);
        }
        if opacity {
            // The ink in hand, as strong as it will show.
            rgb(ink::DYES[i.look.get().0], v).setFill();
            dish.fill();
        }
        if grain {
            if let Some(tile) = tile(i.look.get().0) {
                NSGraphicsContext::saveGraphicsState_class();
                dish.addClip();
                tile.colorWithAlphaComponent(1.0).setFill();
                if let Some(cg) = NSGraphicsContext::currentContext() {
                    objc2_core_graphics::CGContext::set_alpha(Some(&cg.CGContext()), 0.1 + 0.8 * v);
                }
                dish.fill();
                NSGraphicsContext::restoreGraphicsState_class();
            }
        }
        let a = (130.0 + 280.0 * v).to_radians();
        if (light || opacity) && v > 0.55 { rgb(0x15161C, 1.0) } else { white(1.0) }.setFill();
        disc(NSPoint::new(c.x + a.cos() * 14.0, c.y + a.sin() * 14.0), 2.4).fill();
    }

    fn draw_button(&self) {
        let (s, i) = (self.bounds().size, self.ivars());
        let done = i.arg as isize == DONE;
        let r = s.height / 2.0;
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect(0.0, 0.0, s.width, s.height), r, r);
        let hover = i.hover.get() && i.on.get();
        white(if done { if hover { 0.86 } else { 1.0 } } else if hover { 0.2 } else { 0.1 }).setFill();
        path.fill();
        self.subviews().iter().for_each(|v| v.setAlphaValue(if i.on.get() { 1.0 } else { 0.35 }));
    }

    /// Give a little, like something soft.
    fn wobble(&self) {
        let Some(layer) = self.layer() else { return };
        let c = self.middle();
        let squash = |by: f64| {
            let t = CATransform3D::new_translation(c.x, c.y, 0.0);
            unsafe { NSValue::valueWithCATransform3D(t.scale(by, by, 1.0).translate(-c.x, -c.y, 0.0)) }
        };
        let a = objc2_quartz_core::CASpringAnimation::animationWithKeyPath(Some(ns_string!("transform")));
        unsafe {
            a.setFromValue(Some(&squash(0.8)));
            a.setToValue(Some(&squash(1.0)));
        }
        a.setStiffness(420.0);
        a.setDamping(13.0);
        a.setDuration(a.settlingDuration());
        layer.addAnimation_forKey(&a, Some(ns_string!("wobble")));
    }
}

/// The light knob's face: from a dark room to a lit one.
fn lamp(v: f64) -> Retained<NSColor> {
    let mix = |a: f64, b: f64| a + (b - a) * v;
    NSColor::colorWithSRGBRed_green_blue_alpha(mix(0.06, 1.0), mix(0.07, 0.97), mix(0.12, 0.88), 1.0)
}

fn disc(c: NSPoint, r: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithOvalInRect(rect(c.x - r, c.y - r, r * 2.0, r * 2.0))
}

/// A texture as a color that repeats.
fn tile(texture: usize) -> Option<Retained<NSColor>> {
    thread_local!(static TILES: RefCell<HashMap<usize, Retained<NSColor>>> = RefCell::new(HashMap::new()));
    TILES.with_borrow_mut(|t| {
        if let Some(c) = t.get(&texture) {
            return Some(c.clone());
        }
        let side = ink::TILE as f64 / 2.0;
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), &*ink::grain(texture)?, NSSize::new(side, side));
        let c = NSColor::colorWithPatternImage(&image);
        t.insert(texture, c.clone());
        Some(c)
    })
}

/// The ink as the background of a box.
pub struct Card {
    pub view: Retained<NSView>,
    pic: Retained<CALayer>,
    grain: Retained<CALayer>,
    veil: Retained<CAShapeLayer>,
}
pub const PALETTE: usize = 0;
pub const DOWNLOADS: usize = 1;
pub const EXTENSIONS: usize = 2;

/// The picture behind a window's chrome, once docked and once more inside
/// the floating sidebar.
pub struct InkUi {
    host: Retained<NSView>,
    pic: Retained<CALayer>,
    grain: Retained<CALayer>,
    peek: Retained<NSView>,
    peek_pic: Retained<CALayer>,
    peek_grain: Retained<CALayer>,
    /// And behind each box that opens: the palette, downloads, extensions.
    pub cards: [Card; 3],
    /// Calms the ink behind text. While painting, only where text will be.
    veil: Retained<CAShapeLayer>,
    peek_veil: Retained<CAShapeLayer>,
    /// The frosted glass, which ink replaces.
    glass: Vec<Retained<NSView>>,
    /// How much of the ink shows.
    opacity: f64,
    /// The ink's average hue, which text takes on.
    hue: [f64; 2],
    /// What is on show (the ink, or none).
    shown: Option<InkDef>,
    /// Text colors: none for plain chrome, else whether the ink is bright.
    pub tone: Option<bool>,
    pics: HashMap<u64, CFRetained<CGImage>>,
    /// Ink of private windows, which is never written down.
    unsaved: HashMap<u64, Vec<u8>>,
}

fn cover(layer: &CALayer) {
    layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityResizeAspectFill });
    layer.setMasksToBounds(true);
}

impl InkUi {
    pub fn new(mtm: MainThreadMarker, root: &NSView, below: &NSView, peek_shape: &NSView, glass: Vec<Retained<NSView>>) -> Self {
        let make = || {
            let v = NSView::new(mtm);
            v.setWantsLayer(true);
            v.setHidden(true);
            let (pic, grain, veil) = (CALayer::new(), CALayer::new(), CAShapeLayer::new());
            veil.setFillRule(unsafe { objc2_quartz_core::kCAFillRuleEvenOdd });
            cover(&pic);
            if let Some(l) = v.layer() {
                l.addSublayer(&pic);
                l.addSublayer(&grain);
                l.addSublayer(&veil);
            }
            (v, pic, grain, veil)
        };
        let (host, pic, grain, veil) = make();
        let (peek, peek_pic, peek_grain, peek_veil) = make();
        let cards = [(); 3].map(|_| {
            let (view, pic, grain, veil) = make();
            Card { view, pic, grain, veil }
        });
        root.addSubview_positioned_relativeTo(&host, NSWindowOrderingMode::Above, Some(below));
        peek_shape.addSubview(&peek);
        InkUi { host, pic, grain, peek, peek_pic, peek_grain, cards, veil, peek_veil, glass, opacity: 1.0, hue: [0.0; 2], shown: None, tone: None, pics: HashMap::new(), unsaved: HashMap::new() }
    }
}

struct Press {
    from: [f32; 2],
    at: Instant,
    pouring: bool,
    stirring: bool,
}

/// How much of a new ink shows in the bars and the sidebar: little, so they
/// stand apart from the page.
const FAINT_INK: f64 = 0.2;

/// Inks the first-run tour offers: a name, the sheet's color and its dyes.
pub const MOODS: [(&str, u32, [usize; 4]); 6] = [
    ("Dusk", 0x1A1D3F, [7, 8, 2, 7]),
    ("Ember", 0x2C1526, [1, 2, 3, 1]),
    ("Tide", 0x10242A, [6, 5, 9, 6]),
    ("Meadow", 0x10242A, [4, 5, 3, 4]),
    ("Bloom", 0x2C1526, [8, 1, 7, 8]),
    ("Paper", 0xF2ECE2, [0, 3, 8, 0]),
];

/// How a painting session starts.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    /// The panel, with the whole window as the sheet.
    Panel,
    /// The tour pours one of `MOODS` behind its page.
    Mood(usize),
    /// The tour lets one drop fall at a point of the window.
    Drop(f64, f64),
}

/// Painting: exists while the panel is open, or while the tour's ink is wet.
pub struct InkSession {
    win: isize,
    space: usize,
    studio: Studio,
    pad: Retained<InkView>,
    panel: Retained<DimView>,
    link: Retained<CADisplayLink>,
    drop: Retained<InkView>,
    flow: Retained<InkView>,
    light: Retained<InkView>,
    grit: Retained<InkView>,
    opacity: Retained<InkView>,
    dyes: Vec<Retained<InkView>>,
    undo: Retained<InkView>,
    press: Option<Press>,
    grain: f64,
    texture: usize,
    back: [f32; 3],
    /// The ink itself changed since the panel opened.
    touched: bool,
    /// Poured by the tour: no panel, and it is kept once dry.
    tour: bool,
}

thread_local! {
    static WRITERS: RefCell<Vec<std::thread::JoinHandle<()>>> = const { RefCell::new(Vec::new()) };
}

/// Wait for pictures still being written.
pub fn finish_writing() {
    for w in WRITERS.take() {
        let _ = w.join();
    }
}

fn file(dir: &Path, id: u64, ext: &str) -> PathBuf {
    dir.join("ink").join(format!("{id:x}.{ext}"))
}

fn encode(bytes: &[u8], jpeg: bool) -> Option<Vec<u8>> {
    let image = ink::image(bytes, ink::W, ink::H, false)?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    let quality = NSNumber::new_f64(0.92);
    let value: &AnyObject = &quality;
    let props = NSDictionary::from_slices(&[unsafe { NSImageCompressionFactor }], &[value]);
    let kind = if jpeg { NSBitmapImageFileType::JPEG } else { NSBitmapImageFileType::PNG };
    unsafe { rep.representationUsingType_properties(kind, &props) }.map(|d| d.to_vec())
}

/// Pixels of a kept picture, blue first with four bytes each.
fn decode(path: &Path) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&std::fs::read(path).ok()?))?;
    let (w, h, step) = (rep.pixelsWide() as usize, rep.pixelsHigh() as usize, rep.bitsPerPixel() as usize / 8);
    if w != ink::W || h != ink::H || step < 3 || rep.bitsPerSample() != 8 {
        return None;
    }
    let row = rep.bytesPerRow() as usize;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    let px = unsafe { std::slice::from_raw_parts(data, row * h) };
    Some(px.chunks(row).flat_map(|r| r[..w * step].chunks(step).flat_map(|p| [p[2], p[1], p[0], 255])).collect())
}

/// A deep sheet in the space's own color, and inks that go with it.
fn starting(color: u32) -> ([f32; 3], Vec<usize>) {
    let [_, a, b] = ink::lab(color);
    let mut near: Vec<usize> = (1..9).collect();
    let far = |i: usize| {
        let [_, x, y] = ink::lab(ink::DYES[i]);
        (x - a).hypot(y - b)
    };
    near.sort_by(|p, q| far(*p).total_cmp(&far(*q)));
    ([0.24, a * 0.45, b * 0.45], vec![near[0], near[1], near[2], near[0]])
}

fn strength(base: u32) -> f64 {
    ink::TEXT[match base { TEXT => 0, FAINT => 2, _ => 1 }]
}

fn solid([r, g, b]: [f64; 3], alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}

impl App {
    /// A chrome text color, suited to what is behind it.
    pub(super) fn tone(&self, base: u32) -> Retained<NSColor> {
        let Some(day) = self.w.ink.tone else { return rgb(base, 1.0) };
        solid(ink::text(day, self.w.ink.hue), strength(base))
    }

    /// The same for what is in a tab: on ink the selected one is a light pill.
    pub(super) fn tab_tone(&self, active: bool, base: u32) -> Retained<NSColor> {
        if !active || self.w.ink.tone.is_none() {
            return self.tone(base);
        }
        solid(ink::pill(self.w.ink.hue).1, strength(base))
    }

    pub(super) fn tab_fill(&self, active: bool, hover: bool) -> Retained<NSColor> {
        if active && self.w.ink.tone.is_some() {
            return solid(ink::pill(self.w.ink.hue).0, 1.0);
        }
        self.wash(if active { 0.11 } else if hover { 0.05 } else { 0.0 })
    }

    /// The fill of a pill or button: as strong as `alpha` on plain chrome.
    pub(super) fn wash(&self, alpha: f64) -> Retained<NSColor> {
        white(match self.w.ink.tone {
            None => alpha,
            Some(false) => alpha * 1.5,
            Some(true) => (alpha * 4.5).min(0.7),
        })
    }

    /// Dress a panel that opens from a button in the status line: the ink
    /// continues in it from the window below.
    pub(super) fn dress_panel(&self, card: usize, popover: &NSPopover, button: &NSView, size: NSSize) {
        let name = unsafe { if self.w.ink.tone == Some(true) { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
        popover.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        popover.setContentSize(size);
        let all = self.w.root.bounds().size;
        let x = self.panel_left(button, size.width);
        self.w.ink.cards[card].view.setFrame(rect(-x, -(all.height - STATUS_H - size.height), all.width, all.height));
    }

    /// Where such a panel starts: over its button, but inside the window.
    fn panel_left(&self, button: &NSView, width: f64) -> f64 {
        let f = button.frame();
        (f.origin.x + (f.size.width - width) / 2.0).min(self.w.root.bounds().size.width - width - PAGE_GAP).max(0.0)
    }

    pub(super) fn open_panel(&self, popover: &NSPopover, button: &NSView, width: f64) {
        let f = button.frame();
        let middle = self.panel_left(button, width) + width / 2.0;
        popover.showRelativeToRect_ofView_preferredEdge(rect(middle - 1.0, f.origin.y, 2.0, f.size.height), &self.w.status, NSRectEdge::MinY);
    }

    /// The colors of a switch: its track and its knob.
    pub(super) fn switch_colors(&self, on: bool) -> (Retained<NSColor>, Retained<NSColor>) {
        match (on, self.w.ink.tone) {
            (false, _) => (self.wash(0.14), self.tone(MUTED)),
            (true, None) => (rgb(ACCENT, 1.0), white(1.0)),
            (true, Some(true)) => (self.tone(TEXT), white(1.0)),
            (true, Some(false)) => (self.tone(TEXT), solid(ink::pill(self.w.ink.hue).1, 1.0)),
        }
    }

    /// Cover the ink as much as its opacity asks.
    fn veil(&self) {
        let ui = &self.w.ink;
        let Some(day) = ui.tone else { return };
        let (shade, strength) = ink::cover(ui.opacity, day);
        let color = NSColor::colorWithSRGBRed_green_blue_alpha(shade, shade, shade, strength);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for v in [&ui.veil, &ui.peek_veil].into_iter().chain(ui.cards.iter().map(|c| &c.veil)) {
            v.setFillColor(Some(&color.CGColor()));
        }
        CATransaction::commit();
    }

    /// Recolor the parts of the chrome that keep one color.
    fn retint(&mut self) {
        self.veil();
        self.tell_tour();
        let (muted, faint) = (self.tone(MUTED), self.tone(FAINT));
        let w = &self.w;
        for t in [&w.side_new_text, &w.folder_add_text, &w.address_text, &w.hint_text] {
            t.setTextColor(Some(&muted));
        }
        w.info.setTextColor(Some(&faint));
        // Only the stand-in for a missing icon takes this color.
        for (_, icon) in &w.ext_buttons {
            icon.setContentTintColor(Some(&self.tone(MUTED)));
        }
        for i in [&w.side_new_icon, &w.folder_add_icon, &w.space_add_icon, &w.reload.1, &w.ext_all.1] {
            i.setContentTintColor(Some(&muted));
        }
        for v in w.plus.subviews().iter() {
            if let Ok(i) = v.downcast::<NSImageView>() {
                i.setContentTintColor(Some(&muted));
            }
        }
        for f in &w.folder_views {
            // Folders lead the list: as strong as text gets on ink.
            f.name.setTextColor(Some(&*if w.ink.tone.is_some() { self.tone(TEXT) } else { muted.clone() }));
            f.icon.setContentTintColor(Some(&muted));
            f.chevron.setContentTintColor(Some(&faint));
        }
        set_bg(&w.folder_rule, &self.wash(0.07));
        self.layout_spaces();
        self.tint_palette();
        self.refresh();
        self.refresh_downloads();
        self.refresh_ext_panel();
    }

    /// The ink of the space on screen.
    fn ink_def(&self) -> Option<InkDef> {
        self.w.spaces.get(self.w.space).and_then(|s| s.ink.clone())
    }

    fn tour_pouring(&self) -> bool {
        self.ink.as_ref().is_some_and(|s| s.tour)
    }

    /// The tour's page chose an ink (its place in `MOODS`).
    pub(super) fn tour_ink(&mut self, mood: usize) {
        if mood < MOODS.len() {
            self.paint(Start::Mood(mood));
        }
    }

    /// The tour's page was clicked, at a point of the window.
    pub(super) fn tour_drop(&mut self, x: f64, y: f64) {
        self.paint(Start::Drop(x, y));
    }

    /// What Dim's clear page needs to know to be readable.
    pub(super) fn tone_name(&self) -> &'static str {
        match self.w.ink.tone {
            None => "plain",
            Some(true) => "day",
            Some(false) => "night",
        }
    }

    fn painting_here(&self) -> bool {
        self.ink.as_ref().is_some_and(|s| s.win == self.w.id)
    }

    /// Part of every layout: put the ink where the window now is, and show
    /// the current space's if that changed.
    pub(super) fn ink_layout(&mut self) {
        let size = self.w.root.bounds().size;
        let all = rect(0.0, 0.0, size.width, size.height);
        let under = self.w.side_peek.frame().origin.y;
        let ui = &self.w.ink;
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        ui.host.setFrame(all);
        ui.peek.setFrame(rect(0.0, -under, size.width, size.height));
        for l in [&ui.pic, &ui.grain, &ui.peek_pic, &ui.peek_grain].into_iter().chain(ui.cards.iter().flat_map(|c| [&c.pic, &c.grain])) {
            l.setFrame(all);
        }
        let whole = CGMutablePath::new();
        let around = CGMutablePath::new();
        unsafe {
            CGMutablePath::add_rect(Some(&whole), std::ptr::null(), all);
            CGMutablePath::add_rect(Some(&around), std::ptr::null(), all);
            // The layer's y runs up, the window's down.
            let page = self.w.content.frame();
            let hole = rect(page.origin.x, size.height - page.origin.y - page.size.height, page.size.width, page.size.height);
            if hole.size.width > 2.0 * PAGE_RADIUS && hole.size.height > 2.0 * PAGE_RADIUS {
                CGMutablePath::add_rounded_rect(Some(&around), std::ptr::null(), hole, PAGE_RADIUS, PAGE_RADIUS);
            }
        }
        ui.veil.setPath(Some(if self.w.clear || (self.painting_here() && !self.tour_pouring()) { &around } else { &whole }));
        ui.peek_veil.setPath(Some(&whole));
        for c in &ui.cards {
            c.veil.setPath(Some(&whole));
        }
        if let Some(s) = self.ink.as_ref().filter(|s| s.win == self.w.id) {
            s.studio.layer.setFrame(all);
            s.pad.setFrame(all);
            s.panel.setFrame(rect((size.width - PANEL_W - 22.0).max(8.0), self.w.title_h + 14.0, PANEL_W, PANEL_H));
        }
        CATransaction::commit();
        if !self.painting_here() {
            self.show_ink();
        }
    }

    fn show_ink(&mut self) {
        let want = self.ink_def();
        if want == self.w.ink.shown {
            return;
        }
        let pic = want.as_ref().and_then(|d| self.ink_picture(d.id));
        let fresh = self.w.ink.shown.is_none();
        CATransaction::begin();
        // From one ink to another it fades, as spaces slide; else it is just there.
        CATransaction::setDisableActions(fresh || !self.motion());
        CATransaction::setAnimationDuration(MOTION);
        let ui = &self.w.ink;
        let object = pic.as_deref().map(|p| { let p: &AnyObject = p.as_ref(); p });
        for l in [&ui.pic, &ui.peek_pic].into_iter().chain(ui.cards.iter().map(|c| &c.pic)) {
            unsafe { l.setContents(object) };
        }
        CATransaction::commit();
        let on = pic.is_some();
        if let Some(d) = want.as_ref().filter(|_| on) {
            self.show_grain(d.texture, d.grain);
        }
        self.show_glass(!on);
        self.w.ink.opacity = want.as_ref().map_or(1.0, |d| d.opacity);
        self.w.ink.hue = pic.as_deref().map_or([0.0; 2], ink::hue);
        self.w.ink.tone = want.as_ref().filter(|_| on).map(|d| d.day);
        self.w.ink.shown = want;
        self.retint();
    }

    fn show_glass(&self, on: bool) {
        for g in &self.w.ink.glass {
            g.setHidden(!on);
        }
        self.w.ink.host.setHidden(on);
        self.w.ink.peek.setHidden(on);
        for c in &self.w.ink.cards {
            c.view.setHidden(on);
        }
    }

    fn show_grain(&self, texture: usize, amount: f64) {
        let tile = tile(texture);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for l in [&self.w.ink.grain, &self.w.ink.peek_grain].into_iter().chain(self.w.ink.cards.iter().map(|c| &c.grain)) {
            l.setBackgroundColor(tile.as_ref().map(|c| c.CGColor()).as_deref());
            l.setOpacity((amount.powf(1.4) * 0.5) as f32);
        }
        CATransaction::commit();
    }

    fn ink_picture(&mut self, id: u64) -> Option<CFRetained<CGImage>> {
        if let Some(p) = self.w.ink.pics.get(&id) {
            return Some(p.clone());
        }
        let bytes = std::fs::read(file(self.w.dir.as_ref()?, id, "jpg")).ok()?;
        let p: CFRetained<CGImage> = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&bytes))?.CGImage()?.into();
        self.w.ink.pics.insert(id, p.clone());
        Some(p)
    }

    /// Forget a picture that no space uses any more.
    pub(super) fn drop_ink(&mut self, def: &InkDef) {
        self.w.ink.pics.remove(&def.id);
        self.w.ink.unsaved.remove(&def.id);
        if let Some(dir) = &self.w.dir {
            finish_writing();
            for ext in ["jpg", "png"] {
                let _ = std::fs::remove_file(file(dir, def.id, ext));
            }
        }
    }

    // ---- painting --------------------------------------------------------

    /// Open the ink panel for the space on screen.
    pub(super) fn open_ink(&mut self) {
        if self.painting_here() && !self.tour_pouring() {
            return self.close_ink();
        }
        self.close_palette();
        self.paint(Start::Panel);
    }

    fn paint(&mut self, start: Start) {
        let motion = self.motion();
        let mood = match start { Start::Mood(m) => Some(MOODS[m]), _ => None };
        // More ink on a sheet the tour has wet already.
        let wet = self.painting_here() && self.tour_pouring() && start != Start::Panel;
        if !wet {
            self.close_ink();
            if !self.open_sheet(start == Start::Panel, mood.map(|m| ink::lab(m.1))) {
                return;
            }
        }
        if start == Start::Panel {
            return;
        }
        if let (Start::Drop(x, y), Some(s)) = (start, &mut self.ink) {
            // Each drop is another color.
            s.studio.set.dye = 1 + s.studio.set.dye % 8;
            self.ink_event(Ink::Down(x, y));
            self.ink_event(Ink::Up);
        }
        if let (Some((_, back, inks)), Some(s)) = (mood, &mut self.ink) {
            s.touched = true;
            s.back = ink::lab(back);
            let back = s.back;
            s.studio.clear(back);
            // Twice over, so little of the bare sheet is left.
            s.studio.pour(&inks);
            s.studio.pour(&[inks[1], inks[0], 9, inks[2]]);
            self.ink_changed(240, None);
        }
        if !motion {
            self.close_ink();
        }
    }

    /// Wet the current space's ink, with the panel or for the tour. False if
    /// this Mac cannot.
    fn open_sheet(&mut self, panel: bool, sheet: Option<[f32; 3]>) -> bool {
        let space = self.w.space;
        let def = self.ink_def();
        finish_writing();
        let kept = def.as_ref().and_then(|d| match &self.w.dir {
            Some(dir) => decode(&file(dir, d.id, "png")),
            None => self.w.ink.unsaved.get(&d.id).cloned(),
        });
        let (mut back, inks) = starting(self.w.spaces[space].color);
        back = sheet.unwrap_or(back);
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        let mut studio = match Studio::new(kept.as_deref(), back, def.as_ref().is_some_and(|d| d.day), seed) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("dim: ink: {e}");
                self.set_notice("ink needs a graphics chip Dim can use");
                return false;
            }
        };
        studio.set = self.ink_last.clone();
        studio.set.light = def.as_ref().map_or(0.5, |d| d.light as f32);
        if kept.is_none() {
            studio.set.dye = inks[1];
        }
        cover(&studio.layer);
        let mtm = self.mtm;
        let pad = InkView::new(mtm, Kind::Pad, 0);
        let scrim: &NSView = &self.w.palette.scrim;
        if panel {
            self.w.root.addSubview_positioned_relativeTo(&pad, NSWindowOrderingMode::Below, Some(scrim));
        } else {
            // Under everything: the tour's page takes the clicks.
            self.w.root.addSubview_positioned_relativeTo(&pad, NSWindowOrderingMode::Above, Some(&self.w.ink.host));
        }
        let link = unsafe { pad.displayLinkWithTarget_selector(&pad, sel!(inkTick:)) };
        // As fast as the display goes.
        let top = self.w.window.screen().map(|s| s.maximumFramesPerSecond()).unwrap_or(60) as f32;
        link.setPreferredFrameRateRange(CAFrameRateRange { minimum: top.min(60.0), maximum: top, preferred: top });
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::currentRunLoop(), NSRunLoopCommonModes) };
        let (grain, texture) = def.as_ref().map(|d| (d.grain, d.texture)).unwrap_or((0.4, 0));
        let mut session = self.build_ink_panel(studio, pad, link, space, grain, texture.min(3), back);
        session.tour = !panel;
        session.panel.setHidden(!panel);
        self.w.ink.host.layer().unwrap().insertSublayer_above(&session.studio.layer, Some(&self.w.ink.pic));
        self.ink = Some(session);
        self.show_grain(texture.min(3), grain);
        self.show_glass(false);
        if self.w.ink.tone.is_none() {
            self.w.ink.opacity = FAINT_INK;
            self.w.ink.tone = Some(false);
            self.retint();
        }
        self.layout();
        let fresh = kept.is_none();
        let motion = self.motion();
        if let Some(s) = &mut self.ink {
            if fresh && panel {
                s.touched = true;
                s.studio.pour(&inks);
                if !motion {
                    s.studio.settle(240);
                }
            }
            s.studio.redraw();
            if panel {
                self.w.window.makeFirstResponder(Some(&s.pad));
            }
        }
        if !panel {
            self.sync_ink();
            return true;
        }
        // The page steps aside: the whole window is the sheet.
        self.animated(|a| a.w.content.setAlphaValue(0.0));
        if let (true, Some(s)) = (motion, &self.ink) {
            Self::glide(&s.panel, 12.0, true);
            s.drop.wobble();
        }
        self.sync_ink();
        true
    }

    /// Dry it, keep it, and give the page back.
    pub(super) fn close_ink(&mut self) {
        let Some(win) = self.ink.as_ref().map(|s| s.win) else { return };
        let here = self.w.id;
        self.focus(win);
        let Some(mut s) = self.ink.take() else { return };
        s.link.invalidate();
        self.ink_last = s.studio.set.clone();
        let old = self.w.spaces.get(s.space).and_then(|d| d.ink.clone());
        let mut def = InkDef { id: 0, day: s.studio.want_day, grain: s.grain, texture: s.texture, light: s.studio.set.light as f64, opacity: self.w.ink.opacity };
        let changed = s.touched || old.as_ref().is_none_or(|o| o.light != def.light);
        if let (false, Some(o)) = (changed, &old) {
            (def.id, def.day) = (o.id, o.day);
        } else if let Some(dry) = s.studio.finish() {
            def.id = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(1);
            def.day = s.studio.want_day;
            if let Some(p) = ink::image(&dry.seen, ink::W, ink::H, false) {
                self.w.ink.pics.insert(def.id, p);
            }
            match self.w.dir.clone() {
                Some(dir) => {
                    let id = def.id;
                    let writer = std::thread::spawn(move || {
                        let _ = std::fs::create_dir_all(dir.join("ink"));
                        for (bytes, ext) in [(&dry.seen, "jpg"), (&dry.ink, "png")] {
                            if let Some(data) = encode(bytes, ext == "jpg") {
                                let _ = std::fs::write(file(&dir, id, ext), data);
                            }
                        }
                    });
                    WRITERS.with_borrow_mut(|w| w.push(writer));
                }
                None => {
                    self.w.ink.unsaved.insert(def.id, dry.ink);
                }
            }
        }
        if let Some(space) = self.w.spaces.get_mut(s.space) {
            space.ink = Some(def.clone());
        }
        self.end_painting(s);
        self.save_session();
        if let Some(o) = old.filter(|o| o.id != def.id) {
            self.drop_ink(&o);
        }
        self.focus(here);
    }

    /// Back to plain glass.
    pub(super) fn remove_ink(&mut self, space: usize) {
        if self.painting_here() {
            if let Some(s) = self.ink.take() {
                s.link.invalidate();
                self.ink_last = s.studio.set.clone();
                self.end_painting(s);
            }
        }
        let old = self.w.spaces.get_mut(space).and_then(|s| s.ink.take());
        self.layout();
        self.save_session();
        if let Some(o) = old {
            self.drop_ink(&o);
        }
    }

    /// Take the painting things off the window (`self.ink` is already empty).
    fn end_painting(&mut self, s: InkSession) {
        // Show the finished picture under the live one before that goes.
        self.w.ink.shown = None;
        self.w.ink.tone = None;
        self.show_ink();
        if self.w.ink.shown.is_none() {
            self.show_glass(true);
            self.retint();
        }
        s.studio.layer.removeFromSuperlayer();
        s.pad.removeFromSuperview();
        s.panel.removeFromSuperview();
        if !s.tour {
            self.animated(|a| a.w.content.setAlphaValue(1.0));
            if let Some(tab) = self.w.tabs.get(self.w.active) {
                self.w.window.makeFirstResponder(Some(&tab.web));
            }
        }
        self.layout();
    }

    /// The window is going away with its panel open.
    pub(super) fn abandon_ink(&mut self) {
        if self.painting_here() {
            if let Some(s) = self.ink.take() {
                s.link.invalidate();
            }
        }
    }

    fn build_ink_panel(&self, studio: Studio, pad: Retained<InkView>, link: Retained<CADisplayLink>, space: usize, grain: f64, texture: usize, back: [f32; 3]) -> InkSession {
        let mtm = self.mtm;
        let panel = DimView::new(mtm, Role::None, 0);
        set_radius(&panel, 24.0);
        if let Some(l) = panel.layer() {
            l.setMasksToBounds(true);
        }
        // Smoked glass: the ink moves behind it.
        let glass = NSVisualEffectView::new(mtm);
        glass.setMaterial(NSVisualEffectMaterial::HUDWindow);
        glass.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        glass.setState(NSVisualEffectState::Active);
        glass.setFrame(rect(0.0, 0.0, PANEL_W, PANEL_H));
        panel.addSubview(&glass);
        let smoke = NSView::new(mtm);
        set_bg(&smoke, &rgb(0x131419, 0.7));
        smoke.setFrame(glass.frame());
        panel.addSubview(&smoke);
        set_border(&panel, &white(0.16), 1.0);
        let scrim: &NSView = &self.w.palette.scrim;
        self.w.root.addSubview_positioned_relativeTo(&panel, NSWindowOrderingMode::Below, Some(scrim));
        let add = |kind: Kind, arg: usize, frame: NSRect, says: &str| {
            let v = InkView::new(mtm, kind, arg);
            v.setFrame(frame);
            v.setToolTip(Some(&ns(says)));
            v.setAccessibilityElement(true);
            v.setAccessibilityLabel(Some(&ns(says)));
            panel.addSubview(&v);
            v
        };

        // The drop, with the inks floating round it.
        let c = NSPoint::new(PANEL_W / 2.0, 124.0);
        let side = RING_R + 4.0;
        let drop = add(Kind::Drop, SIZE, rect(c.x - side, c.y - side, side * 2.0, side * 2.0), "Pull the edge to change the drop size");
        let dyes = ink::DYES.iter().enumerate().map(|(i, _)| {
            let a = (i as f64 * 36.0 - 90.0).to_radians();
            let name = ["White", "Red", "Orange", "Yellow", "Green", "Teal", "Blue", "Violet", "Pink", "Midnight"][i];
            add(Kind::Dye, i, rect(c.x + a.cos() * 82.0 - 17.0, c.y + a.sin() * 82.0 - 17.0, 34.0, 34.0), name)
        }).collect();

        let knob = |arg: usize, x: f64, name: &str, says: &str| {
            let k = add(Kind::Knob, arg, rect(x - 38.0, 226.0, 76.0, 76.0), says);
            let l = label(mtm, name, &font(11.5, false, false), &white(0.8));
            l.setAlignment(NSTextAlignment::Center);
            place(&l, x - 38.0, 309.0, 76.0);
            panel.addSubview(&l);
            k
        };
        let flow = knob(FLOW, 50.0, "Flow", "Flow: from honey to water");
        let light = knob(LIGHT, 126.0, "Light", "Light: darker or brighter");
        let grit = knob(GRAIN, 202.0, "Grain", "Grain: click for another texture");
        let opacity = knob(OPACITY, 278.0, "Opacity", "Opacity: how much of the ink shows round the page");

        let button = |tag: isize, x: f64, w: f64, icon: &str, says: &str| {
            let b = add(Kind::Button, tag as usize, rect(x, 334.0, w, 32.0), says);
            if tag == DONE {
                let l = label(mtm, "Done", &font(12.5, false, true), &rgb(0x15161C, 1.0));
                l.setAlignment(NSTextAlignment::Center);
                place(&l, 0.0, 16.0, w);
                b.addSubview(&l);
            } else {
                let i = symbol(mtm, icon, 12.0, &white(0.95));
                i.setFrame(rect(0.0, 0.0, w, 32.0));
                b.addSubview(&i);
            }
            b
        };
        let undo = button(UNDO, 18.0, 32.0, "arrow.uturn.backward", "Undo");
        button(FRESH, 56.0, 32.0, "drop", "Start again with a clean sheet");
        button(LUCKY, 94.0, 32.0, "shuffle", "Surprise me");
        button(DONE, PANEL_W - 18.0 - 84.0, 84.0, "", "Done");
        InkSession { win: self.w.id, space, studio, pad, panel, link, drop, flow, light, grit, opacity, dyes, undo, press: None, grain, texture, back, touched: false, tour: false }
    }

    /// Bring the panel in step with the ink.
    pub(super) fn sync_ink(&mut self) {
        let Some(s) = &self.ink else { return };
        let set = &s.studio.set;
        // In steps too small to see, so a still drop is not drawn again.
        let wet = if s.studio.busy() { 1.0 } else { (s.studio.wetness as f64 * 120.0).round() / 120.0 };
        s.drop.show(set.size as f64, (set.dye, wet), true);
        s.flow.show(set.flow as f64, (0, 0.0), s.flow.ivars().on.get());
        s.light.show(set.light as f64, (0, 0.0), s.light.ivars().on.get());
        s.grit.show(s.grain, (s.texture, 0.0), s.grit.ivars().on.get());
        s.opacity.show(self.w.ink.opacity, (set.dye, 0.0), s.opacity.ivars().on.get());
        for (i, d) in s.dyes.iter().enumerate() {
            d.show(0.0, (0, 0.0), i == set.dye);
        }
        s.undo.show(0.0, (0, 0.0), s.studio.can_undo());
        let day = s.studio.want_day;
        if self.w.ink.tone != Some(day) {
            self.w.ink.tone = Some(day);
            self.retint();
        }
    }

    /// Where on the sheet a point of the window is (the sheet covers it).
    fn on_sheet(&self, x: f64, y: f64) -> [f32; 2] {
        let s = self.w.root.bounds().size;
        let w = s.width.max(s.height * 1.6);
        let h = w / 1.6;
        [((x + (w - s.width) / 2.0) / w).clamp(0.0, 1.0) as f32, ((y + (h - s.height) / 2.0) / h).clamp(0.0, 1.0) as f32]
    }

    /// A click in the trackpad at every dot a dial passes, and a firmer one
    /// at its middle and its ends.
    fn feel(&self, was: f64, now: f64) {
        let dot = |v: f64| (v * (DOTS - 1) as f64 + 1e-6).floor() as i32;
        if was == now {
            return;
        }
        let stop = now <= 0.0 || now >= 1.0 || (was < 0.5) != (now < 0.5);
        if stop {
            self.tap(NSHapticFeedbackPattern::LevelChange);
        } else if dot(was) != dot(now) {
            self.tap(NSHapticFeedbackPattern::Alignment);
        }
    }

    pub(super) fn ink_event(&mut self, ev: Ink) {
        if matches!(ev, Ink::Close) {
            return self.close_ink();
        }
        let motion = self.motion();
        let at = match ev {
            Ink::Down(x, y) | Ink::Move(x, y) => self.on_sheet(x, y),
            _ => [0.0; 2],
        };
        if let (Ink::Knob(OPACITY, v), true) = (&ev, self.painting_here()) {
            self.feel(self.w.ink.opacity, *v);
            self.w.ink.opacity = v.clamp(0.0, 1.0);
            self.veil();
            return self.sync_ink();
        }
        if let (Ink::Knob(i, v), Some(s)) = (&ev, &self.ink) {
            let was = [s.studio.set.flow as f64, s.studio.set.size as f64, s.grain, s.studio.set.light as f64][*i % 4];
            self.feel(was, *v);
        }
        let mut grain = None;
        let Some(s) = self.ink.as_mut().filter(|s| s.win == self.w.id) else { return };
        // Without motion each change shows its settled result.
        let mut settle = 0;
        match ev {
            Ink::Tick => {
                if let Some(p) = &mut s.press {
                    // Held in place: it pours until the button is let go.
                    if !p.stirring && !p.pouring && motion && p.at.elapsed().as_millis() > 170 {
                        p.pouring = true;
                        s.studio.drop_at(p.from, true);
                    }
                }
                let more = s.studio.tick() || s.press.is_some();
                if !more {
                    s.link.setPaused(true);
                    if s.tour {
                        return self.close_ink();
                    }
                }
                return self.sync_ink();
            }
            Ink::Down(..) => {
                s.studio.keep();
                s.touched = true;
                s.press = Some(Press { from: at, at: Instant::now(), pouring: false, stirring: false });
            }
            Ink::Move(..) => {
                let Some(p) = &mut s.press else { return };
                let far = ((at[0] - p.from[0]) * 1.6).hypot(at[1] - p.from[1]);
                if !p.stirring && far < 0.012 {
                    return;
                }
                if !p.stirring {
                    p.stirring = true;
                    s.studio.lift();
                }
                s.studio.stir(p.from, at);
                p.from = at;
            }
            Ink::Up => {
                let Some(p) = s.press.take() else { return };
                s.studio.lift();
                if !p.stirring && !p.pouring {
                    s.studio.drop_at(p.from, false);
                }
                settle = if p.stirring { 60 } else { 150 };
            }
            Ink::Knob(i, v) => match i {
                FLOW => s.studio.set.flow = v as f32,
                SIZE => s.studio.set.size = v as f32,
                LIGHT => s.studio.set_light(v as f32),
                _ => {
                    s.grain = v;
                    grain = Some((s.texture, v));
                }
            },
            Ink::Dye(i) => {
                s.studio.set.dye = i.min(ink::DYES.len() - 1);
                if motion {
                    s.drop.wobble();
                }
            }
            Ink::Texture => {
                s.texture = (s.texture + 1) % ink::TEXTURES;
                // A click on no grain asks to see some.
                s.grain = s.grain.max(0.15);
                grain = Some((s.texture, s.grain));
            }
            Ink::Undo => {
                s.press = None;
                s.studio.undo();
            }
            Ink::Close => {}
        }
        self.ink_changed(settle, grain);
    }

    /// Something was done to the ink: start the clock again, or without
    /// motion go straight to the result.
    fn ink_changed(&mut self, settle: usize, grain: Option<(usize, f64)>) {
        let motion = self.motion();
        if let Some((texture, amount)) = grain {
            self.show_grain(texture, amount);
        }
        if let Some(s) = &mut self.ink {
            if settle > 0 && !motion {
                s.studio.settle(settle);
            }
            if s.link.isPaused() {
                s.studio.redraw();
            }
            s.link.setPaused(false);
        }
        self.sync_ink();
    }

    pub(super) fn ink_button(&mut self, tag: isize) {
        if tag == DONE {
            return self.close_ink();
        }
        let Some(win) = self.ink.as_ref().map(|s| s.win) else { return };
        self.focus(win);
        let mut settle = 0;
        let Some(s) = &mut self.ink else { return };
        match tag {
            UNDO => return self.ink_event(Ink::Undo),
            FRESH => {
                s.studio.keep();
                s.touched = true;
                let back = s.back;
                s.studio.clear(back);
            }
            LUCKY => {
                s.studio.keep();
                s.touched = true;
                let mut rng = ink::Rng::new(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1));
                rng.below(9);
                s.back = if rng.below(10) < 3 { ink::lab(ink::DYES[0]) } else { ink::lab([0x1A1D3F, 0x2C1526, 0x10242A, 0x1C1C22, 0x2A1A12][rng.below(5)]) };
                let first = rng.below(9);
                let inks: Vec<usize> = (0..2 + rng.below(2)).map(|i| (first + i * (2 + rng.below(2))) % 9).collect();
                let back = s.back;
                s.studio.clear(back);
                s.studio.pour(&inks);
                settle = 240;
            }
            _ => return,
        }
        self.ink_changed(settle, None);
    }

    /// `dimctl ink …`, for tests.
    pub(super) fn ink_control(&mut self, rest: &str) -> String {
        let mut parts = rest.split(' ');
        let what = parts.next().unwrap_or("");
        let v: Vec<f64> = parts.filter_map(|p| p.parse().ok()).collect();
        let n = |i: usize| v.get(i).copied().unwrap_or(0.0);
        match what {
            "open" if self.ink.is_none() => self.open_ink(),
            "close" => self.close_ink(),
            "remove" => self.remove_ink(self.w.space),
            // Window points, as a pointer would give them.
            "drop" => {
                self.ink_event(Ink::Down(n(0), n(1)));
                self.ink_event(Ink::Up);
            }
            "down" => self.ink_event(Ink::Down(n(0), n(1))),
            "move" => self.ink_event(Ink::Move(n(0), n(1))),
            "up" => self.ink_event(Ink::Up),
            "dye" => self.ink_event(Ink::Dye(n(0) as usize)),
            "knob" => self.ink_event(Ink::Knob(n(0) as usize, n(1))),
            "undo" => self.ink_event(Ink::Undo),
            "button" => self.ink_button(FIRST_TAG + n(0) as isize),
            "texture" => self.ink_event(Ink::Texture),
            _ => {}
        }
        let mid = |v: &[f32], at: f32| {
            let mut v = v.to_vec();
            v.sort_by(f32::total_cmp);
            v.get(((v.len() as f32 - 1.0) * at) as usize).copied().unwrap_or(0.0)
        };
        let live = self.ink.as_ref().map(|s| {
            format!(
                r#"{{"light":{:.2},"wet":{:.2},"day":{},"running":{},"undo":{},"frame_ms":[{:.2},{:.2}],"gpu_ms":[{:.2},{:.2}]}}"#,
                s.studio.set.light, s.studio.wetness, s.studio.want_day, !s.link.isPaused(), s.studio.can_undo(),
                mid(&s.studio.frames, 0.5), mid(&s.studio.frames, 0.95), mid(&s.studio.gpu, 0.5), mid(&s.studio.gpu, 0.95)
            )
        });
        format!(
            r#"{{"ok":true,"live":{},"shown":{},"glass":{},"opacity":{:.2},"page":{},"tone":{}}}"#,
            live.unwrap_or_else(|| "null".into()),
            self.w.ink.shown.is_some(),
            !self.w.ink.glass[0].isHidden(),
            self.w.ink.opacity,
            self.w.content.alphaValue(),
            match self.w.ink.tone { None => "\"plain\"", Some(true) => "\"day\"", Some(false) => "\"night\"" }
        )
    }
}
