//! Ink themes in the window: showing a space's picture behind the chrome,
//! and the panel for painting it. (`ink_store` keeps the pictures.)

use super::ink_store::{Inks, Picture};
use super::*;
use crate::ink::{self, Studio};
use objc2::{DefinedClass, define_class};
use objc2_core_graphics::{CGMutablePath, CGPath, CGPathElement};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange, CALayer, CAShapeLayer, CATransaction, CATransform3D, NSValueCATransform3DAdditions};

/// A space's ink, in `spaces.json`. The pictures are `ink/<id>.jpg` (as seen)
/// and `ink/<id>.png` (the ink itself, to wet it again), beside that file.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InkDef {
    pub(super) id: u64,
    /// Bright enough for dark text.
    day: bool,
    grain: f64,
    texture: usize,
    #[serde(default = "middle")]
    light: f64,
    /// How much of it shows round the page: 0 is a trace, 1 all of it.
    #[serde(default = "full")]
    pub(super) opacity: f64,
    /// Which of `MOODS` it is, if it was poured and then left alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mood: Option<usize>,
}

impl InkDef {
    /// The ink of a space of this color that was not painted.
    pub(super) fn stock(color: u32) -> InkDef {
        let [l, a, b] = ink::lab(color);
        let far = |hex: u32| {
            let [x, y, z] = ink::lab(hex);
            (x - l).powi(2) + (y - a).powi(2) + (z - b).powi(2)
        };
        let near = (0..SPACE_COLORS.len()).min_by(|p, q| far(SPACE_COLORS[*p].1).total_cmp(&far(SPACE_COLORS[*q].1)));
        InkDef { id: near.unwrap_or(0) as u64 + 1, day: false, grain: 0.4, texture: 0, light: middle(), opacity: FAINT_INK, mood: None }
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }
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
    /// Move the keyboard to the next control of the panel (or the one before).
    Tab(bool),
    /// A picture was read in the background, and some was written.
    Ready(u64, Option<Picture>),
    Written,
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
/// How far the keyboard turns a dial at a time.
const STEP: f64 = 0.05;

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
            // The controls take the keyboard when tabbed to, not when clicked:
            // the sheet keeps it then.
            let clicked = NSApplication::sharedApplication(self.mtm()).currentEvent().is_some_and(|e| e.r#type() == NSEventType::LeftMouseDown);
            self.ivars().kind == Kind::Pad || (!clicked && self.usable())
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_bounds(&self) -> NSRect {
            self.bounds()
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring(&self) {
            let s = self.bounds().size;
            match self.ivars().kind {
                Kind::Pad => {}
                Kind::Button => NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), s.height / 2.0, s.height / 2.0).fill(),
                Kind::Dye => disc(self.middle(), 15.0).fill(),
                Kind::Knob | Kind::Drop => disc(self.middle(), s.width / 2.0 - 1.0).fill(),
            }
        }

        // What assistive apps are told, and can do. The label is the tooltip.
        #[unsafe(method_id(accessibilityRole))]
        fn ax_role(&self) -> Option<Retained<NSString>> {
            let role: &NSString = unsafe {
                match self.ivars().kind {
                    Kind::Pad => NSAccessibilityGroupRole,
                    Kind::Knob | Kind::Drop => NSAccessibilitySliderRole,
                    Kind::Dye => NSAccessibilityRadioButtonRole,
                    Kind::Button => NSAccessibilityButtonRole,
                }
            };
            Some(role.copy())
        }

        #[unsafe(method_id(accessibilityValue))]
        fn ax_value(&self) -> Option<Retained<AnyObject>> {
            match self.ivars().kind {
                Kind::Knob | Kind::Drop => Some(number((self.ivars().value.get() * 100.0).round())),
                Kind::Dye => Some(number(self.ivars().on.get() as u8 as f64)),
                Kind::Pad | Kind::Button => None,
            }
        }

        #[unsafe(method_id(accessibilityValueDescription))]
        fn ax_value_text(&self) -> Option<Retained<NSString>> {
            matches!(self.ivars().kind, Kind::Knob | Kind::Drop).then(|| ns(&format!("{:.0}%", self.ivars().value.get() * 100.0)))
        }

        #[unsafe(method_id(accessibilityMinValue))]
        fn ax_min(&self) -> Option<Retained<AnyObject>> {
            Some(number(0.0))
        }

        #[unsafe(method_id(accessibilityMaxValue))]
        fn ax_max(&self) -> Option<Retained<AnyObject>> {
            Some(number(100.0))
        }

        #[unsafe(method(isAccessibilityEnabled))]
        fn ax_enabled(&self) -> bool {
            self.usable()
        }

        #[unsafe(method(accessibilityPerformIncrement))]
        fn ax_increment(&self) -> bool {
            self.nudge(STEP)
        }

        #[unsafe(method(accessibilityPerformDecrement))]
        fn ax_decrement(&self) -> bool {
            self.nudge(-STEP)
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            self.press()
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            match self.ivars().kind {
                Kind::Pad => self.send(Ink::Down(p.x, p.y)),
                Kind::Dye | Kind::Button => {
                    self.press();
                }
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
            let done = match event.keyCode() {
                53 => {
                    self.send(Ink::Close);
                    true
                }
                48 => {
                    self.send(Ink::Tab(event.modifierFlags().contains(NSEventModifierFlags::Shift)));
                    true
                }
                // Space and return; then up and right, down and left.
                49 | 36 | 76 => self.press(),
                126 | 124 => self.nudge(STEP),
                125 | 123 => self.nudge(-STEP),
                _ => false,
            };
            if !done {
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

    /// Anything but a button with nothing to do.
    fn usable(&self) -> bool {
        self.ivars().kind != Kind::Button || self.ivars().on.get()
    }

    /// Do what a click does. False if that is nothing.
    fn press(&self) -> bool {
        match self.ivars().kind {
            Kind::Dye => self.send(Ink::Dye(self.ivars().arg)),
            Kind::Button if self.usable() => dispatch_to(self.window().map(|w| w.windowNumber()), Event::Setting(self.ivars().arg as isize)),
            Kind::Knob if self.ivars().arg == GRAIN => self.send(Ink::Texture),
            _ => return false,
        }
        true
    }

    /// Turn a dial a little, or go to the next ink. False if it is neither.
    fn nudge(&self, by: f64) -> bool {
        let i = self.ivars();
        match i.kind {
            Kind::Knob | Kind::Drop => self.send(Ink::Knob(i.arg, (i.value.get() + by).clamp(0.0, 1.0))),
            Kind::Dye => {
                let n = ink::DYES.len();
                self.send(Ink::Dye((i.arg + if by > 0.0 { 1 } else { n - 1 }) % n));
            }
            Kind::Pad | Kind::Button => return false,
        }
        true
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
        let turned = i.value.replace(value) != value;
        if turned || i.look.replace(look) != look || i.on.replace(on) != on {
            self.setNeedsDisplay(true);
        }
        if turned {
            unsafe { NSAccessibilityPostNotification(self, NSAccessibilityValueChangedNotification) };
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
        if grain
            && let Some(tile) = tile(i.look.get().0) {
                NSGraphicsContext::saveGraphicsState_class();
                dish.addClip();
                tile.colorWithAlphaComponent(1.0).setFill();
                if let Some(cg) = NSGraphicsContext::currentContext() {
                    objc2_core_graphics::CGContext::set_alpha(Some(&cg.CGContext()), 0.1 + 0.8 * v);
                }
                dish.fill();
                NSGraphicsContext::restoreGraphicsState_class();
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
        motion::from_the_start(&a);
        a.setStiffness(420.0);
        a.setDamping(13.0);
        a.setDuration(a.settlingDuration());
        layer.addAnimation_forKey(&a, Some(ns_string!("wobble")));
    }
}

/// The part of the panel that has the keyboard.
fn in_use(window: &NSWindow) -> Option<Retained<InkView>> {
    window.firstResponder().and_then(|r| r.downcast::<InkView>().ok())
}

/// A number as accessibility values are handed over.
fn number(v: f64) -> Retained<AnyObject> {
    Retained::into_super(Retained::into_super(Retained::into_super(NSNumber::new_f64(v))))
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

/// The picture behind a window's chrome, once docked and once more inside
/// the floating sidebar.
pub struct InkUi {
    host: Retained<NSView>,
    pic: Retained<CALayer>,
    grain: Retained<CALayer>,
    peek: Retained<NSView>,
    peek_pic: Retained<CALayer>,
    peek_grain: Retained<CALayer>,
    /// And behind the palette.
    pub card: Card,
    /// Calms the ink behind text. While painting, only where text will be.
    veil: Retained<CAShapeLayer>,
    peek_veil: Retained<CAShapeLayer>,
    /// The frosted glass, which ink replaces.
    glass: Vec<Retained<NSView>>,
    /// How much of the ink shows.
    opacity: f64,
    /// How much grain is on it.
    grainy: f64,
    /// The ink's average hue, which text takes on.
    pub(super) hue: [f64; 2],
    /// What is on show (none only with Reduce Transparency).
    shown: Option<InkDef>,
    /// Text colors: none for plain chrome (as above), else whether the ink is bright.
    pub tone: Option<bool>,
    /// Colored for the system's Increase Contrast.
    strong: bool,
    pub inks: Inks,
}

/// What the user asked of macOS (System Settings → Accessibility → Display).
#[derive(Clone, Copy, PartialEq)]
struct Sight {
    /// Reduce Transparency: nothing but plain color behind text.
    plain: bool,
    /// Increase Contrast.
    strong: bool,
}

thread_local! {
    static SIGHT: Cell<Option<Sight>> = const { Cell::new(None) };
}

fn sight() -> Sight {
    if let Some(s) = SIGHT.get() {
        return s;
    }
    let ws = NSWorkspace::sharedWorkspace();
    let s = Sight { plain: ws.accessibilityDisplayShouldReduceTransparency(), strong: ws.accessibilityDisplayShouldIncreaseContrast() };
    SIGHT.set(Some(s));
    s
}

/// Did the user ask macOS for less to see through? Then there is no ink.
pub(super) fn plain() -> bool {
    sight().plain
}

/// Follow those settings for as long as Dim runs.
pub fn watch_sight() {
    let changed = RcBlock::new(|_: std::ptr::NonNull<NSNotification>| dispatch(Event::Sight));
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    std::mem::forget(unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification), None, None, &changed) });
}

/// The ink on a layer is about to be another: what is there now fades out over
/// that, under any that still does so already.
fn fade_from_ink(layer: &CALayer) {
    let Some(was) = (unsafe { layer.contents() }) else { return };
    let old = CALayer::new();
    cover(&old);
    old.setFrame(layer.bounds());
    old.setOpacity(0.0);
    unsafe { old.setContents(Some(&was)) };
    layer.insertSublayer_atIndex(&old, 0);
    let gone = old.clone();
    let done = block2::RcBlock::new(move || gone.removeFromSuperlayer());
    CATransaction::begin();
    unsafe { CATransaction::setCompletionBlock(Some(&done)) };
    old.addAnimation_forKey(&motion::ease("opacity", 1.0, 0.0), Some(ns_string!("dim-was")));
    CATransaction::commit();
}

fn cover(layer: &CALayer) {
    layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityResizeAspectFill });
    layer.setMasksToBounds(true);
}

impl InkUi {
    /// For tests: does the edge of the bare ink go along with the page's?
    pub(super) fn edge_moves(&self) -> bool {
        unsafe { self.veil.animationForKey(ns_string!("dim-veil")) }.is_some()
    }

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
        let (view, card_pic, card_grain, card_veil) = make();
        let card = Card { view, pic: card_pic, grain: card_grain, veil: card_veil };
        root.addSubview_positioned_relativeTo(&host, NSWindowOrderingMode::Above, Some(below));
        peek_shape.addSubview(&peek);
        InkUi { host, pic, grain, peek, peek_pic, peek_grain, card, veil, peek_veil, glass, opacity: 1.0, grainy: 0.0, hue: [0.0; 2], shown: None, tone: None, strong: false, inks: Inks::default() }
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
pub(super) const FAINT_INK: f64 = 0.2;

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
    /// The other buttons: a clean sheet, a surprise, done.
    buttons: [Retained<InkView>; 3],
    press: Option<Press>,
    grain: f64,
    texture: usize,
    back: [f32; 3],
    /// The ink itself changed since the panel opened.
    touched: bool,
    /// Which of `MOODS` is on the sheet, and nothing else.
    mood: Option<usize>,
    /// Poured by the tour: no panel, and it is kept once dry.
    tour: bool,
}

/// A deep sheet in the space's own color, and inks that go with it.
pub(super) fn starting(color: u32) -> ([f32; 3], Vec<usize>) {
    let [_, a, b] = ink::lab(color);
    let mut near: Vec<usize> = (1..9).collect();
    let far = |i: usize| {
        let [_, x, y] = ink::lab(ink::DYES[i]);
        (x - a).hypot(y - b)
    };
    near.sort_by(|p, q| far(*p).total_cmp(&far(*q)));
    // No dye is grey, but white and midnight make a silver.
    let inks = if a.hypot(b) < 0.03 { vec![0, 9, 0, 0] } else { vec![near[0], near[1], near[2], near[0]] };
    ([0.24, a * 0.45, b * 0.45], inks)
}

fn strength(base: u32) -> f64 {
    if sight().strong {
        return 1.0;
    }
    ink::TEXT[match base { TEXT => 0, FAINT => 2, _ => 1 }]
}

fn solid([r, g, b]: [f64; 3], alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}

/// What a path is made of, in order: only between two that are alike in this
/// can one turn into the other.
fn steps(path: &CGPath) -> Vec<i32> {
    unsafe extern "C-unwind" fn note(all: *mut std::ffi::c_void, step: std::ptr::NonNull<CGPathElement>) {
        // SAFETY: `all` is the list below.
        unsafe { (*all.cast::<Vec<i32>>()).push(step.as_ref().r#type.0) };
    }
    let mut all = Vec::new();
    unsafe { CGPath::apply(Some(path), (&raw mut all).cast(), Some(note)) };
    all
}

impl App {
    /// A chrome text color, suited to what is behind it.
    pub(super) fn tone(&self, base: u32) -> Retained<NSColor> {
        let Some(day) = self.w.ink.tone else {
            // With more contrast, what was muted is text, and faint is nearly.
            let base = match base {
                MUTED if sight().strong => TEXT,
                FAINT if sight().strong => 0xB4BCC9,
                _ => base,
            };
            return rgb(base, 1.0);
        };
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

    /// A line in a panel: a little of the text's color, so it shows on bright
    /// ink too, where white does not.
    pub(super) fn trace(&self, alpha: f64) -> Retained<NSColor> {
        self.tone(TEXT).colorWithAlphaComponent(alpha)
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
        let (shade, strength) = ink::cover(ui.opacity, ui.grainy, day, sight().strong);
        let color = NSColor::colorWithSRGBRed_green_blue_alpha(shade, shade, shade, strength);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for v in [&ui.veil, &ui.peek_veil, &ui.card.veil] {
            v.setFillColor(Some(&color.CGColor()));
        }
        CATransaction::commit();
    }

    /// Recolor the parts of the chrome that keep one color.
    fn retint(&mut self) {
        self.w.ink.strong = sight().strong;
        self.veil();
        self.sync_pages();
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
        self.refresh_space_panel();
        self.light_anchor();
    }

    /// The ink to show behind the chrome: always some, unless the user asked
    /// macOS for less.
    fn ink_wanted(&self) -> Option<InkDef> {
        let space = self.w.spaces.get(self.w.space).filter(|_| !sight().plain)?;
        Some(space.shown_ink()).map(|d| if self.w.ink.inks.is_lost(d.id) { space.own_ink() } else { d })
    }

    /// Whether the ink of space `i` is bright, so that text on it is dark. Not
    /// if the bars are plain: those are dark.
    pub(super) fn bright_ink(&self, i: usize) -> bool {
        let Some(space) = self.w.spaces.get(i).filter(|_| !sight().plain) else { return false };
        // While it is poured behind a page, that goes along with the bars.
        // (While one paints there is no page to see.)
        if let Some(s) = self.ink.as_ref().filter(|s| s.tour && s.win == self.w.id && s.space == i) {
            return s.studio.want_day;
        }
        let ink = space.shown_ink();
        ink.day && !self.w.ink.inks.is_lost(ink.id)
    }

    /// The accessibility settings for the display changed.
    pub(super) fn sight_changed(&mut self) {
        SIGHT.set(None);
        self.follow_sight();
    }

    fn follow_sight(&mut self) {
        self.each_win(|a| {
            if a.painting_here() {
                a.retint();
            } else {
                a.show_ink();
            }
        });
    }

    /// What was painted for the space on screen, if anything.
    fn ink_def(&self) -> Option<InkDef> {
        self.w.spaces.get(self.w.space).and_then(|s| s.ink.clone())
    }

    pub(super) fn tour_pouring(&self) -> bool {
        self.ink.as_ref().is_some_and(|s| s.tour)
    }

    /// What space `i` is painted with, or is being: none if it was not, and
    /// which of `MOODS` if it is one.
    pub(super) fn painted(&self, i: usize) -> Option<Option<usize>> {
        let wet = self.ink.as_ref().filter(|s| s.win == self.w.id && s.space == i).map(|s| s.mood);
        wet.or_else(|| Some(self.w.spaces.get(i)?.ink.as_ref()?.mood))
    }

    /// Pour an ink behind the page (its place in `MOODS`), for the tour or
    /// the panel of the space on show.
    pub(super) fn pour_mood(&mut self, mood: usize) {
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

    pub(super) fn painting_here(&self) -> bool {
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
        for l in [&ui.pic, &ui.grain, &ui.peek_pic, &ui.peek_grain, &ui.card.pic, &ui.card.grain] {
            l.setFrame(all);
        }
        if let Some(s) = self.ink.as_ref().filter(|s| s.win == self.w.id) {
            s.studio.layer.setFrame(all);
            s.pad.setFrame(all);
            s.panel.setFrame(rect((size.width - PANEL_W - 22.0).max(8.0), self.w.title_h + 14.0, PANEL_W, PANEL_H));
        }
        CATransaction::commit();
        self.veil_shape();
        self.sync_pages();
        if !self.painting_here() {
            self.show_ink();
        }
    }

    /// Calm the ink wherever there will be words over it.
    pub(super) fn veil_shape(&self) {
        let (ui, size) = (&self.w.ink, self.w.root.bounds().size);
        let all = rect(0.0, 0.0, size.width, size.height);
        let painting = self.painting_here() && !self.tour_pouring();
        let whole = CGMutablePath::new();
        let bare = CGMutablePath::new();
        unsafe {
            CGMutablePath::add_rect(Some(&whole), std::ptr::null(), all);
            // The layer's y runs up, the window's down.
            for (card, clear) in self.cards().into_iter().zip(self.w.clear) {
                let page = card.frame();
                let hole = rect(page.origin.x, size.height - page.origin.y - page.size.height, page.size.width, page.size.height);
                if (clear || painting) && !card.isHidden() && hole.size.width > 2.0 * PAGE_RADIUS && hole.size.height > 2.0 * PAGE_RADIUS {
                    CGMutablePath::add_rounded_rect(Some(&bare), std::ptr::null(), hole, PAGE_RADIUS, PAGE_RADIUS);
                }
            }
        }
        // A panel hanging into a page is calm too.
        let drawer = self.drawer_shape(|x, y| (x, size.height - y));
        let bare = match &drawer {
            Some(d) => CGPath::new_copy_by_subtracting_path(Some(&bare), Some(d), false),
            None => CGPath::new_copy(Some(&bare)),
        };
        let around = CGPath::new_copy_by_subtracting_path(Some(&whole), bare.as_deref(), false);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let around = around.as_deref().unwrap_or(&whole);
        let was = ui.veil.path();
        if !was.as_deref().is_some_and(|p| CGPath::equal_to_path(Some(p), Some(around))) {
            let key = ns_string!("dim-veil");
            // It goes along with the page's edge, if it is the same page's.
            let seen = unsafe { ui.veil.presentationLayer() }.and_then(|l| l.downcast::<CAShapeLayer>().ok()).and_then(|l| l.path()).or(was);
            match seen.filter(|p| self.in_motion && steps(p) == steps(around)) {
                Some(from) => {
                    let along = objc2_quartz_core::CABasicAnimation::animationWithKeyPath(Some(ns_string!("path")));
                    unsafe { along.setFromValue(Some((*from).as_ref())) };
                    motion::from_the_start(&along);
                    along.setDuration(MOTION);
                    along.setTimingFunction(Some(&objc2_quartz_core::CAMediaTimingFunction::functionWithName(unsafe { objc2_quartz_core::kCAMediaTimingFunctionEaseOut })));
                    ui.veil.addAnimation_forKey(&along, Some(key));
                }
                None => ui.veil.removeAnimationForKey(key),
            }
            ui.veil.setPath(Some(around));
        }
        ui.peek_veil.setPath(Some(&whole));
        ui.card.veil.setPath(Some(&whole));
        CATransaction::commit();
    }

    pub(super) fn show_ink(&mut self) {
        let mut want = self.ink_wanted();
        if want == self.w.ink.shown {
            if self.w.ink.strong != sight().strong {
                self.retint();
            }
            return;
        }
        // A jump past the neighbours: rather than hold everything up, what is
        // there stays until the picture has been read, some 30 ms.
        if self.motion() && self.w.window.isVisible() && want.as_ref().is_some_and(|d| self.ink_coming(d.id)) {
            return;
        }
        let mut pic = want.as_ref().and_then(|d| self.ink_picture(d.id));
        if let (Some(d), None) = (&want, &pic) {
            // Its files are gone or damaged: the space's own ink, then.
            self.w.ink.inks.lose(d.id);
            want = self.ink_wanted();
            pic = want.as_ref().and_then(|d| self.ink_picture(d.id));
        }
        let fresh = self.w.ink.shown.is_none();
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let ui = &self.w.ink;
        for l in [&ui.pic, &ui.peek_pic, &ui.card.pic] {
            // From one ink to another it fades, as spaces slide; else it is just there.
            if !fresh && pic.is_some() && self.motion() {
                fade_from_ink(l);
            }
            unsafe { l.setContents(pic.as_ref().map(|p| p.sheet.contents())) };
        }
        CATransaction::commit();
        let on = pic.is_some();
        if let Some(d) = want.as_ref().filter(|_| on) {
            self.show_grain(d.texture, d.grain);
        }
        self.show_glass(!on);
        self.w.ink.opacity = want.as_ref().map_or(1.0, |d| d.opacity);
        self.w.ink.hue = pic.as_ref().map_or([0.0; 2], |p| p.hue);
        self.w.ink.tone = want.as_ref().filter(|_| on).map(|d| d.day);
        self.w.ink.shown = want;
        self.retint();
        self.prepare_inks();
    }

    fn show_glass(&self, on: bool) {
        for g in &self.w.ink.glass {
            g.setHidden(!on);
        }
        self.w.ink.host.setHidden(on);
        self.w.ink.peek.setHidden(on);
        self.w.ink.card.view.setHidden(on);
    }

    fn show_grain(&mut self, texture: usize, amount: f64) {
        self.w.ink.grainy = amount;
        self.veil();
        let tile = tile(texture);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for l in [&self.w.ink.grain, &self.w.ink.peek_grain, &self.w.ink.card.grain] {
            l.setBackgroundColor(tile.as_ref().map(|c| c.CGColor()).as_deref());
            l.setOpacity(ink::grain_strength(amount) as f32);
        }
        CATransaction::commit();
    }

    // ---- painting --------------------------------------------------------

    /// Open the ink panel for the space on screen.
    pub(super) fn open_ink(&mut self) {
        if self.painting_here() && !self.tour_pouring() {
            return self.close_ink();
        }
        self.close_palette();
        self.close_drawer();
        self.paint(Start::Panel);
    }

    fn paint(&mut self, start: Start) {
        // Where ink is not shown, the tour goes straight to the result.
        let still = !self.motion();
        let motion = !still && !sight().plain;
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
            s.mood = match start { Start::Mood(m) => Some(m), _ => None };
            s.back = ink::lab(back);
            let back = s.back;
            s.studio.clear(back);
            // Twice over, so little of the bare sheet is left.
            s.studio.pour(&inks);
            s.studio.pour(&[inks[1], inks[0], 9, inks[2]]);
            if !motion && !still {
                s.studio.settle(240);
            }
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
        let kept = def.as_ref().and_then(|d| self.ink_sheet(d.id));
        let (mut back, inks) = starting(self.w.spaces[space].color);
        back = sheet.unwrap_or(back);
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        let mut studio = match Studio::new(kept.as_ref(), back, def.as_ref().is_some_and(|d| d.day), seed) {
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
        self.animated(|a| a.cards().into_iter().for_each(|c| c.setAlphaValue(0.0)));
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
        let mut def = InkDef { id: 0, day: s.studio.want_day, grain: s.grain, texture: s.texture, light: s.studio.set.light as f64, opacity: self.w.ink.opacity, mood: s.mood };
        let changed = s.touched || old.as_ref().is_none_or(|o| o.light != def.light);
        if let (false, Some(o)) = (changed, &old) {
            (def.id, def.day) = (o.id, o.day);
        } else if let Some(dry) = s.studio.finish() {
            def.id = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(1);
            def.day = s.studio.want_day;
            self.keep_ink(def.id, dry, old);
        } else {
            self.spoil_ink(s);
            self.focus(here);
            return;
        }
        if let Some(space) = self.w.spaces.get_mut(s.space) {
            space.ink = Some(def);
        }
        let tour = s.tour;
        self.end_painting(s);
        self.save_session();
        if sight().plain && !tour {
            self.set_notice("ink saved: Reduce Transparency is on, so the bars stay plain");
        }
        self.focus(here);
    }

    /// The graphics chip failed while painting: the space keeps the ink it had.
    fn spoil_ink(&mut self, s: InkSession) {
        s.link.invalidate();
        self.end_painting(s);
        self.set_notice("the graphics chip stopped: the ink is as it was before");
    }

    /// How much of the ink of space `i` shows.
    pub(super) fn opacity_of(&self, i: usize) -> f64 {
        if self.painting_here() && i == self.w.space {
            return self.w.ink.opacity;
        }
        self.w.spaces.get(i).map_or(FAINT_INK, |s| s.shown_ink().opacity)
    }

    /// Show this much of the ink of the space on screen.
    pub(super) fn set_opacity(&mut self, v: f64) {
        let v = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.feel(self.opacity_of(self.w.space), v);
        if let Some(s) = self.w.spaces.get_mut(self.w.space) {
            match &mut s.ink {
                Some(d) => d.opacity = v,
                None => s.opacity = Some(v),
            }
        }
        if self.w.ink.tone.is_some() {
            self.w.ink.opacity = v;
            if let Some(d) = &mut self.w.ink.shown {
                d.opacity = v;
            }
            self.veil();
        }
    }

    /// Forget what was painted: the space is back to the ink of its color,
    /// showing as much of it.
    pub(super) fn remove_ink(&mut self, space: usize) {
        if self.ink.as_ref().is_some_and(|s| s.win == self.w.id && s.space != space) {
            self.close_ink();
        }
        let shows = self.opacity_of(space);
        if self.painting_here()
            && let Some(s) = self.ink.take() {
                s.link.invalidate();
                self.ink_last = s.studio.set.clone();
                self.end_painting(s);
            }
        let old = self.w.spaces.get_mut(space).and_then(|s| {
            s.opacity = Some(shows);
            s.ink.take()
        });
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
            // It was bare, and is until the page is back.
            self.w.clear = [true; 2];
            self.animated(|a| a.cards().into_iter().for_each(|c| c.setAlphaValue(1.0)));
            if let Some(web) = self.page() {
                self.w.window.makeFirstResponder(Some(web));
            }
        }
        self.layout();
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

        let button = |tag: isize, x: f64, w: f64, icon: &'static str, says: &str| {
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
        let buttons = [
            button(FRESH, 56.0, 32.0, "drop", "Start again with a clean sheet"),
            button(LUCKY, 94.0, 32.0, "shuffle", "Surprise me"),
            button(DONE, PANEL_W - 18.0 - 84.0, 84.0, "", "Done"),
        ];
        pad.setAccessibilityElement(true);
        pad.setAccessibilityLabel(Some(ns_string!("Ink: click for a drop, drag to stir")));
        panel.setAccessibilityElement(false);
        InkSession { win: self.w.id, space, studio, pad, panel, link, drop, flow, light, grit, opacity, dyes, undo, buttons, press: None, grain, texture, back, touched: false, mood: self.ink_def().and_then(|d| d.mood), tour: false }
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
        let ev = match ev {
            Ink::Close => return self.close_ink(),
            Ink::Tab(back) => return self.tab_ink(back),
            Ink::Ready(id, picture) => return self.ink_ready(id, picture),
            Ink::Written => return self.ink_written(),
            ev => ev,
        };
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
                if s.studio.failed() {
                    return self.ink.take().map_or((), |s| self.spoil_ink(s));
                }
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
                s.mood = None;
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
                // The arrow keys move on to the ink they chose.
                if in_use(&self.w.window).is_some_and(|v| v.ivars().kind == Kind::Dye) {
                    self.w.window.makeFirstResponder(Some(&s.dyes[s.studio.set.dye]));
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
            Ink::Close | Ink::Tab(_) | Ink::Ready(..) | Ink::Written => {}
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

    /// Tab goes round the panel's controls. The ten inks count as one: the
    /// arrow keys go through those.
    fn tab_ink(&mut self, back: bool) {
        let Some(s) = self.ink.as_ref().filter(|s| s.win == self.w.id && !s.tour) else { return };
        let mut stops = vec![&s.pad, &s.drop, &s.dyes[s.studio.set.dye], &s.flow, &s.light, &s.grit, &s.opacity];
        stops.extend(std::iter::once(&s.undo).chain(&s.buttons).filter(|b| b.usable()));
        let on = self.w.window.firstResponder();
        let at = stops.iter().position(|v| on.as_deref().is_some_and(|r| std::ptr::addr_eq(r, Retained::as_ptr(v))));
        let next = at.map_or(0, |i| (i + if back { stops.len() - 1 } else { 1 }) % stops.len());
        self.w.window.makeFirstResponder(Some(stops[next]));
    }

    pub(super) fn ink_button(&mut self, tag: isize) {
        if tag == DONE {
            return self.close_ink();
        }
        let Some(win) = self.ink.as_ref().map(|s| s.win) else { return };
        self.focus(win);
        let mut settle = 0;
        let Some(s) = &mut self.ink else { return };
        if matches!(tag, FRESH | LUCKY) {
            s.mood = None;
        }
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
            "tab" => self.tab_ink(false),
            // What a key or an assistive app does to the control in use.
            "more" | "less" | "press" => {
                if let Some(v) = in_use(&self.w.window) {
                    match what {
                        "more" => v.nudge(STEP),
                        "less" => v.nudge(-STEP),
                        _ => v.press(),
                    };
                }
            }
            // As if the graphics chip had failed.
            "fail" => {
                if let Some(s) = &self.ink {
                    s.studio.fail();
                }
            }
            // As if Reduce Transparency and Increase Contrast were on (1) or off.
            "sight" => {
                SIGHT.set(Some(Sight { plain: n(0) != 0.0, strong: n(1) != 0.0 }));
                self.follow_sight();
            }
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
        // The control the keyboard is on, as a screen reader hears it.
        let on = in_use(&self.w.window).map(|v| {
            let text = |s: Option<Retained<NSString>>| s.map(|s| s.to_string()).unwrap_or_default();
            [text(v.accessibilityRole()), text(v.accessibilityLabel()), text(v.accessibilityValueDescription())].join("|")
        });
        format!(
            r#"{{"ok":true,"live":{},"id":{},"stock":{},"shown":{},"glass":{},"opacity":{:.2},"page":{},"tone":{},"text":{},"ready":{},"focus":{}}}"#,
            live.unwrap_or_else(|| "null".into()),
            self.ink_def().map_or(0, |d| d.id),
            self.w.ink.shown.as_ref().map_or(0, |d| if d.id <= SPACE_COLORS.len() as u64 { d.id } else { 0 }),
            self.w.ink.shown.is_some(),
            !self.w.ink.glass[0].isHidden(),
            self.w.ink.opacity,
            self.w.content.alphaValue(),
            match self.w.ink.tone { None => "\"plain\"", Some(true) => "\"day\"", Some(false) => "\"night\"" },
            json(&self.w.hint_text.textColor().map(|c| format!("{c:?}")).unwrap_or_default()),
            self.w.ink.inks.count(),
            json(&on.unwrap_or_default()),
        )
    }
}
