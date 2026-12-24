//! The panel that opens with a right-click on a space's chip: its color, its ink, its pages, its name.

use super::ink_ui::MOODS;
use super::*;
use objc2::Message;
use objc2_quartz_core::{CAGradientLayer, CATransaction, kCAGradientLayerConic, kCAGradientLayerRadial};

/// What is in the drawer of a space. It is made anew each time.
pub(super) struct SpacePanel {
    pub(super) list: Retained<DimView>,
    /// What can be clicked, and its name.
    pub(super) parts: RefCell<Vec<(String, Retained<DimView>)>>,
    /// How much of the ink shows: the one thing that stays, as it may be in
    /// the middle of a drag.
    slider: Retained<DimView>,
    groove: Retained<NSView>,
    filled: Retained<NSView>,
    knob: Retained<NSView>,
}

const W: f64 = 260.0;
const SIDE: f64 = 14.0;
const ROW: f64 = 30.0;
/// The slider: how high it is, and its knob.
const SLIDER: f64 = 22.0;
const KNOB: f64 = 14.0;
/// How pages can be, and what is kept of that.
const PAGES: [(&str, Option<bool>, &str); 3] = [
    ("Auto", None, "Light pages on bright ink, dark pages on dark ink"),
    ("Light", Some(true), "Ask pages to be light"),
    ("Dark", Some(false), "Ask pages to be dark"),
];
/// What `Role::SpaceDo` does.
const PAINT: u32 = 0;
const RENAME: u32 = 1;
const DELETE: u32 = 2;

impl SpacePanel {
    pub(super) fn new(mtm: MainThreadMarker) -> Self {
        let list = DimView::new(mtm, Role::None, 0);
        let slider = DimView::new(mtm, Role::SpaceOpacity, 0);
        slider.setToolTip(Some(ns_string!("How much of the ink shows")));
        let [groove, filled, knob] = [2.0, 2.0, KNOB / 2.0].map(|r| {
            let v = NSView::new(mtm);
            set_radius(&v, r);
            slider.addSubview(&v);
            v
        });
        list.addSubview(&slider);
        SpacePanel { list, parts: RefCell::default(), slider, groove, filled, knob }
    }
}

/// A round drop of these colors, as the tour shows its inks.
fn drop_view(mtm: MainThreadMarker, colors: &[u32], size: f64) -> Retained<NSView> {
    let v = NSView::new(mtm);
    set_radius(&v, size / 2.0);
    let Some(layer) = v.layer() else { return v };
    layer.setMasksToBounds(true);
    let add = |colors: Vec<Retained<NSColor>>, kind, from: NSPoint, to: NSPoint| {
        let g = CAGradientLayer::new();
        let colors: Vec<Retained<AnyObject>> = colors.iter().map(|c| { let c = c.CGColor(); let c: &AnyObject = (*c).as_ref(); c.retain() }).collect();
        unsafe { g.setColors(Some(&NSArray::from_retained_slice(&colors))) };
        g.setType(kind);
        g.setStartPoint(from);
        g.setEndPoint(to);
        g.setFrame(rect(0.0, 0.0, size, size));
        layer.addSublayer(&g);
    };
    let round = colors.iter().chain(colors.first()).map(|c| rgb(*c, 1.0)).collect();
    add(round, unsafe { kCAGradientLayerConic }, NSPoint::new(0.46, 0.46), NSPoint::new(0.0, 0.2));
    // Light from the top left.
    add(vec![white(0.5), white(0.0)], unsafe { kCAGradientLayerRadial }, NSPoint::new(0.3, 0.76), NSPoint::new(0.68, 0.38));
    v
}

impl App {
    /// Open the panel of a space, or close it.
    pub(super) fn toggle_space_panel(&mut self, i: usize) {
        if i < self.w.spaces.len() {
            self.toggle_drawer(Panel::Space(i));
        }
    }

    /// Bring it up to date if it is open.
    pub(super) fn refresh_space_panel(&self) {
        if let Some(Panel::Space(i)) = self.w.drawer.open() {
            self.fill_space_panel(i);
        }
    }

    pub(super) fn fill_space_panel(&self, i: usize) {
        let (mtm, p) = (self.mtm, &self.w.space_panel);
        let Some(space) = self.w.spaces.get(i) else { return self.close_drawer() };
        let slider: &NSView = &p.slider;
        for v in p.list.subviews().iter().filter(|v| !std::ptr::eq::<NSView>(&**v, slider)) {
            v.removeFromSuperview();
        }
        let painted = self.painted(i);
        let mut parts: Vec<(String, Retained<DimView>)> = Vec::new();
        let inner = W - 2.0 * SIDE;
        let title = label(mtm, &space.name, &font(12.5, false, true), &self.tone(TEXT));
        place(&title, SIDE, 20.0, inner);
        p.list.addSubview(&title);
        let caption = |text: &str, y: f64| {
            let l = label(mtm, text, &font(11.0, false, false), &self.tone(MUTED));
            place(&l, SIDE, y, inner);
            p.list.addSubview(&l);
        };
        // A row of round choices, the chosen one with a ring.
        let mut choice = |role: Role, arg: usize, of: usize, y: f64, size: f64, says: &str, on: bool, inside: &NSView| {
            let step = (inner + 8.0) / of as f64;
            let hit = step.min(30.0);
            let v = DimView::new(mtm, role, arg as u32);
            v.setFrame(rect((SIDE - 4.0 + step * arg as f64 + (step - hit) / 2.0).round(), y, hit, hit));
            set_radius(&v, hit / 2.0);
            v.setToolTip(Some(&ns(says)));
            v.set_on(on);
            let at = ((hit - size) / 2.0).round();
            inside.setFrame(rect(at, at, size, size));
            if on {
                let ring = NSView::new(mtm);
                set_radius(&ring, size / 2.0 + 3.5);
                set_border(&ring, &self.tone(TEXT), 1.5);
                ring.setFrame(rect(at - 3.5, at - 3.5, size + 7.0, size + 7.0));
                v.addSubview(&ring);
            }
            v.addSubview(inside);
            p.list.addSubview(&v);
            parts.push((says.to_string(), v));
        };
        caption("Color", 45.0);
        for (c, (name, color)) in SPACE_COLORS.iter().enumerate() {
            let dot = NSView::new(mtm);
            set_bg(&dot, &rgb(*color, 1.0));
            set_radius(&dot, 8.0);
            choice(Role::SpaceColor, c, SPACE_COLORS.len(), 55.0, 16.0, name, space.color == *color, &dot);
        }
        caption("Ink", 101.0);
        let of = MOODS.len() + 1;
        let (_, inks) = ink_ui::starting(space.color);
        let own: Vec<u32> = [inks[0], inks[1], inks[2]].iter().map(|d| crate::ink::DYES[*d]).chain([space.color]).collect();
        choice(Role::SpaceInk, 0, of, 111.0, 21.0, "Match the color", painted.is_none(), &drop_view(mtm, &own, 21.0));
        for (m, (name, back, dyes)) in MOODS.iter().enumerate() {
            let colors: Vec<u32> = dyes[..3].iter().map(|d| crate::ink::DYES[*d]).chain([*back]).collect();
            choice(Role::SpaceInk, m + 1, of, 111.0, 21.0, name, painted == Some(Some(m)), &drop_view(mtm, &colors, 21.0));
        }
        // (In a low window there is no room for both: the ink's own panel has
        // the opacity too.)
        let mut y = 150.0;
        let fits = self.room() >= 308.0;
        p.slider.setHidden(!fits);
        if fits {
            caption("Opacity", y + 6.0);
            p.slider.setFrame(rect(SIDE + 56.0, y - 5.0, inner - 56.0 + (SLIDER - KNOB) / 2.0, SLIDER));
            self.show_opacity(self.opacity_of(i));
            y += 28.0;
        }
        if self.room() >= 280.0 {
            caption("Pages", y + 6.0);
            let track = NSView::new(mtm);
            set_bg(&track, &self.trace(0.08));
            set_radius(&track, SLIDER / 2.0);
            let (x, w) = (SIDE + 56.0, inner - 56.0);
            track.setFrame(rect(x, y - 5.0, w, SLIDER));
            p.list.addSubview(&track);
            let step = w / PAGES.len() as f64;
            for (n, (name, light, tip)) in PAGES.iter().enumerate() {
                let on = space.light == *light;
                let v = DimView::new(mtm, Role::SpacePages, n as u32);
                v.setFrame(rect(x + step * n as f64, y - 5.0, step, SLIDER));
                set_radius(&v, SLIDER / 2.0);
                v.setToolTip(Some(&ns(tip)));
                v.setAccessibilityLabel(Some(&ns(&format!("Pages: {name}"))));
                v.set_on(on);
                if on {
                    set_bg(&v, &self.tab_fill(true, false));
                }
                let text = label(mtm, name, &font(11.0, false, on), &*if on { self.tab_tone(true, TEXT) } else { self.tone(MUTED) });
                text.setAlignment(NSTextAlignment::Center);
                place(&text, 0.0, SLIDER / 2.0, step);
                v.addSubview(&text);
                p.list.addSubview(&v);
                parts.push((format!("Pages: {name}"), v));
            }
            y += 28.0;
        }
        let rule = NSView::new(mtm);
        set_bg(&rule, &self.trace(0.12));
        rule.setFrame(rect(SIDE, y, inner, 1.0));
        p.list.addSubview(&rule);
        y += 6.0;
        let rows = [(PAINT, "drop", if painted == Some(None) { "Edit Your Ink…" } else { "Paint Your Own…" }), (RENAME, "pencil", "Rename"), (DELETE, "trash", "Delete Space")];
        for (what, icon, says) in rows.into_iter().filter(|r| r.0 != DELETE || self.w.spaces.len() > 1) {
            let row = DimView::new(mtm, Role::SpaceDo, what);
            set_radius(&row, 8.0);
            row.setFrame(rect(6.0, y, W - 12.0, ROW));
            let image = symbol(mtm, icon, 11.5, &self.tone(MUTED));
            image.setFrame(rect(8.0, (ROW - 18.0) / 2.0, 18.0, 18.0));
            let text = label(mtm, says, &font(12.5, false, false), &self.tone(TEXT));
            place(&text, 34.0, ROW / 2.0, W - 12.0 - 42.0);
            row.addSubview(&image);
            row.addSubview(&text);
            p.list.addSubview(&row);
            parts.push((says.to_string(), row));
            y += ROW;
        }
        p.list.setAccessibilityLabel(Some(&ns(&format!("Space {}", space.name))));
        self.size_drawer(NSSize::new(W, y + 6.0));
        *p.parts.borrow_mut() = parts;
    }

    /// Put the slider where this much of the ink is.
    fn show_opacity(&self, v: f64) {
        let p = &self.w.space_panel;
        let size = p.slider.bounds().size;
        let (from, long, middle) = (SLIDER / 2.0, size.width - SLIDER, SLIDER / 2.0);
        let x = from + long * v;
        p.slider.set_arg((v * 100.0).round() as u32);
        set_bg(&p.groove, &self.trace(0.2));
        set_bg(&p.filled, &self.tone(MUTED));
        set_bg(&p.knob, &self.tone(TEXT));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        p.groove.setFrame(rect(from - KNOB / 2.0, middle - 2.0, long + KNOB, 4.0));
        p.filled.setFrame(rect(from - KNOB / 2.0, middle - 2.0, x - from + KNOB / 2.0, 4.0));
        p.knob.setFrame(rect(x - KNOB / 2.0, middle - KNOB / 2.0, KNOB, KNOB));
        CATransaction::commit();
    }

    /// The slider was moved: the space it is about shows that at once.
    pub(super) fn fade_space(&mut self, v: f64, done: bool) {
        let Some(Panel::Space(i)) = self.w.drawer.open() else { return };
        self.switch_space(i);
        self.set_opacity(v);
        self.show_opacity(self.opacity_of(i));
        if done {
            self.save_session();
        }
    }

    pub(super) fn hover_space_part(&self, role: Role, arg: u32, inside: bool) {
        // (The chosen one of the pages is filled already.)
        if let Some((_, v)) = self.w.space_panel.parts.borrow().iter().find(|(_, v)| v.role() == role && v.arg() == arg && !(role == Role::SpacePages && v.is_on())) {
            set_bg(v, &self.wash(if !inside { 0.0 } else if role == Role::SpaceDo { 0.06 } else { 0.12 }));
        }
    }

    /// Something in the panel was clicked.
    pub(super) fn space_part(&mut self, role: Role, arg: u32) {
        let Some(Panel::Space(i)) = self.w.drawer.open() else { return };
        match (role, arg) {
            (Role::SpaceColor, c) => self.color_space(i, c as usize),
            (Role::SpacePages, n) => self.set_pages(i, PAGES.get(n as usize).and_then(|p| p.1)),
            (Role::SpaceInk, 0) => self.remove_ink(i),
            (Role::SpaceInk, m) => {
                // It is poured where one can see it.
                self.switch_space(i);
                self.pour_mood(m as usize - 1);
            }
            (_, what) => {
                self.close_drawer();
                match what {
                    PAINT => {
                        self.switch_space(i);
                        self.open_ink();
                    }
                    RENAME => self.start_naming(Named::Space(i)),
                    DELETE => self.delete_space(i),
                    _ => {}
                }
            }
        }
        self.refresh_space_panel();
    }

    /// Give a space one of `SPACE_COLORS`. Ink that was not painted follows.
    pub(super) fn color_space(&mut self, i: usize, color: usize) {
        if let (Some(s), Some((_, color))) = (self.w.spaces.get_mut(i), SPACE_COLORS.get(color)) {
            s.color = *color;
            self.layout();
            self.save_session();
        }
    }

    /// Ask the pages of a space to be light or dark, or to go with its ink.
    fn set_pages(&mut self, i: usize, light: Option<bool>) {
        if let Some(s) = self.w.spaces.get_mut(i) {
            s.light = light;
            self.sync_pages();
            self.save_session();
        }
    }

    /// For tests: what the panel says, if it is open.
    pub(super) fn space_panel_said(&self) -> Option<Vec<String>> {
        matches!(self.w.drawer.open(), Some(Panel::Space(_))).then(|| self.w.space_panel.parts.borrow().iter().map(|(s, v)| if v.is_on() { format!("[{s}]") } else { s.clone() }).collect())
    }
}
