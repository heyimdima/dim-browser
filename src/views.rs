//! Native building blocks: one clickable/hoverable NSView subclass plus
//! small helpers for colors, labels and symbols.

use crate::app::{Event, dispatch_to};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// What a view does when clicked. `None` is a plain container.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    None,
    Tab,
    TabClose,
    /// The speaker on a tab that makes sound: mutes it, or lets it sound.
    TabSound,
    NewTab,
    Back,
    Forward,
    Reload,
    Address,
    PaletteHint,
    Scrim,
    Row,
    /// An extension's toolbar button (index into the loaded extensions).
    ExtAction,
    /// Thin strip at the window's left edge that reveals a hidden sidebar.
    SideEdge,
    /// Backdrop of the sidebar while it floats over the page.
    SidePeek,
    /// The top bar holding the spaces (drags the window, tracks hover).
    SpaceBar,
    /// One space's dot/chip (index).
    Space,
    SpaceAdd,
    /// Drag handle on the sidebar's right edge.
    SideResize,
    /// The gap between two pages side by side.
    SplitResize,
    /// A folder row in the sidebar (folder id).
    Folder,
    FolderAdd,
    /// The downloads button in the status line.
    Downloads,
    /// A row's button in the downloads panel (row index).
    DownloadAction,
    DownloadsClear,
    /// The always-present extensions button in the status line.
    Extensions,
    /// In its panel: an extension's row, its switch, removing it (its place
    /// in the list), and a way to add one (its menu tag).
    ExtRow,
    ExtSwitch,
    ExtRemove,
    ExtAdd,
    /// In a space's panel: one of its colors, one of its inks, a thing to do.
    SpaceColor,
    SpaceInk,
    SpaceDo,
    /// Whether its pages are light or dark.
    SpacePages,
    /// And how much of its ink shows, in percent.
    SpaceOpacity,
}

pub struct ViewIvars {
    role: Cell<Role>,
    arg: Cell<u32>,
    /// Selected, open or switched on: for VoiceOver.
    on: Cell<bool>,
    area: RefCell<Option<Retained<NSTrackingArea>>>,
}

thread_local! {
    /// The tab being pressed or dragged: (window number, tab id).
    pub static TAB_PRESS: Cell<Option<(isize, u32)>> = const { Cell::new(None) };
    /// The slider being dragged.
    pub static SLIDING: RefCell<Option<Retained<DimView>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSView allows subclassing; DimView has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimView"]
    #[ivars = ViewIvars]
    pub struct DimView;

    impl DimView {
        // Top-left origin, like every other UI toolkit.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn can_move_window(&self) -> bool {
            self.role() == Role::SpaceBar
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // A clickable view owns its labels and icons, but not clickable
        // children (the × inside a tab).
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *const NSView {
            // (On its way out, the palette's no longer stops a click.)
            if self.role() == Role::Scrim && !self.ivars().on.get() {
                return std::ptr::null();
            }
            let hit: *const NSView = unsafe { msg_send![super(self), hitTest: point] };
            if hit.is_null() || self.role() == Role::None {
                return hit;
            }
            let child = unsafe { &*hit };
            if let Some(v) = child.downcast_ref::<DimView>()
                && v.role() != Role::None {
                    return hit;
                }
            let me: &NSView = self;
            me
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if matches!(self.role(), Role::None | Role::SpaceBar) {
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
                return;
            }
            if self.role() == Role::Tab {
                // From here an app-wide monitor follows the pointer, so the
                // drag keeps going (and ends) wherever the pointer is.
                TAB_PRESS.set(self.window().map(|w| (w.windowNumber(), self.arg())));
            }
            if self.role() == Role::SpaceOpacity {
                // Followed by the monitor too, however far off its line.
                SLIDING.set(Some(objc2::Message::retain(self)));
                self.slide(event.locationInWindow(), false);
                return;
            }
            self.send(Event::Click(self.role(), self.arg()));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.role() == Role::SideResize {
                self.send(Event::Drag(event.locationInWindow().x, false));
            } else if self.role() == Role::SplitResize {
                self.send(Event::SplitDrag(event.locationInWindow().x, false));
            } else if self.role() == Role::Tab {
                // Followed by the app-wide monitor.
            } else {
                let _: () = unsafe { msg_send![super(self), mouseDragged: event] };
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            if self.role() == Role::SideResize {
                self.send(Event::Drag(event.locationInWindow().x, true));
            } else if self.role() == Role::SplitResize {
                self.send(Event::SplitDrag(event.locationInWindow().x, true));
            } else if self.role() == Role::Tab {
                // Ended by the app-wide monitor.
            } else {
                let _: () = unsafe { msg_send![super(self), mouseUp: event] };
            }
        }

        // The resize handles show the left-right resize cursor.
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            if matches!(self.role(), Role::SideResize | Role::SplitResize) {
                self.addCursorRect_cursor(self.bounds(), &resize_cursor());
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            if matches!(self.role(), Role::Space | Role::Tab | Role::Folder) {
                self.send(Event::Context(self.role(), self.arg()));
            } else {
                let _: () = unsafe { msg_send![super(self), rightMouseDown: event] };
            }
        }

        // Two-finger horizontal swipes over the top bar switch spaces.
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            if matches!(self.role(), Role::SpaceBar | Role::Space | Role::SpaceAdd) {
                self.send(Event::Scroll {
                    dx: event.scrollingDeltaX(),
                    began: event.phase().contains(NSEventPhase::Began),
                    gesture: !event.phase().is_empty(),
                    momentum: !event.momentumPhase().is_empty(),
                });
            } else {
                let _: () = unsafe { msg_send![super(self), scrollWheel: event] };
            }
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, _event: &NSEvent) {
            self.send(Event::Middle(self.role(), self.arg()));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.send(Event::Hover(self.role(), self.arg(), true));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.send(Event::Hover(self.role(), self.arg(), false));
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if self.role() == Role::None || self.ivars().area.borrow().is_some() {
                return;
            }
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    rect(0.0, 0.0, 0.0, 0.0),
                    NSTrackingAreaOptions::MouseEnteredAndExited
                        | NSTrackingAreaOptions::ActiveAlways
                        | NSTrackingAreaOptions::InVisibleRect,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
            *self.ivars().area.borrow_mut() = Some(area);
        }

        // VoiceOver and other assistive apps: every control is one element
        // that says its name, whether it is on, and can be pressed.
        #[unsafe(method(isAccessibilityElement))]
        fn is_ax_element(&self) -> bool {
            self.ax_role().is_some()
        }

        #[unsafe(method_id(accessibilityRole))]
        fn ax_role_name(&self) -> Option<Retained<NSString>> {
            match self.ax_role() {
                Some(role) => Some(role.copy()),
                None => unsafe { msg_send![super(self), accessibilityRole] },
            }
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn ax_label(&self) -> Option<Retained<NSString>> {
            let given: Option<Retained<NSString>> = unsafe { msg_send![super(self), accessibilityLabel] };
            given.filter(|s| !s.is_empty()).or_else(|| self.spoken().map(|s| NSString::from_str(&s))).or_else(|| self.toolTip())
        }

        #[unsafe(method_id(accessibilityValue))]
        fn ax_value(&self) -> Option<Retained<AnyObject>> {
            let slides = (self.role() == Role::SpaceOpacity).then(|| NSString::from_str(&format!("{}%", self.arg())).into_super().into_super());
            let has = matches!(self.role(), Role::Tab | Role::Space | Role::Folder | Role::ExtSwitch | Role::SpaceColor | Role::SpaceInk | Role::SpacePages);
            slides.or_else(|| has.then(|| NSNumber::new_bool(self.ivars().on.get()).into_super().into_super().into_super()))
        }

        #[unsafe(method(isAccessibilitySelected))]
        fn ax_selected(&self) -> bool {
            self.ivars().on.get()
        }

        // Its labels and icons are part of it; only other controls (the ×
        // in a tab) are not.
        #[unsafe(method_id(accessibilityChildren))]
        fn ax_children(&self) -> Option<Retained<NSArray>> {
            if self.ax_role().is_none() {
                return unsafe { msg_send![super(self), accessibilityChildren] };
            }
            let inside: Vec<Retained<AnyObject>> = self.subviews().iter().filter(|v| !v.isHidden() && v.downcast_ref::<DimView>().is_some_and(|d| d.ax_role().is_some())).map(|v| v.into_super().into_super().into_super()).collect();
            Some(NSArray::from_retained_slice(&inside))
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            self.send(Event::Click(self.role(), self.arg()));
            true
        }

        #[unsafe(method(accessibilityPerformIncrement))]
        fn ax_more(&self) -> bool {
            self.step(0.05)
        }

        #[unsafe(method(accessibilityPerformDecrement))]
        fn ax_less(&self) -> bool {
            self.step(-0.05)
        }

        #[unsafe(method(accessibilityPerformShowMenu))]
        fn ax_menu(&self) -> bool {
            let has = matches!(self.role(), Role::Space | Role::Tab | Role::Folder);
            if has {
                self.send(Event::Context(self.role(), self.arg()));
            }
            has
        }

        // The × of a tab only shows under the pointer.
        #[unsafe(method_id(accessibilityCustomActions))]
        fn ax_actions(&self) -> Option<Retained<NSArray<NSAccessibilityCustomAction>>> {
            (self.role() == Role::Tab).then(|| {
                let (win, id) = (self.window().map(|w| w.windowNumber()), self.arg());
                let close = block2::RcBlock::new(move || {
                    dispatch_to(win, Event::Click(Role::TabClose, id));
                    Bool::YES
                });
                let action = NSAccessibilityCustomAction::initWithName_handler(NSAccessibilityCustomAction::alloc(), ns_string!("Close tab"), Some(&close));
                NSArray::from_retained_slice(&[action])
            })
        }
    }
);

impl DimView {
    /// Send an event tagged with the window this view is in: for one in a
    /// panel, the browser window that belongs to.
    fn send(&self, ev: Event) {
        let mut window = self.window();
        while let Some(parent) = window.as_ref().and_then(|w| w.parentWindow()) {
            window = Some(parent);
        }
        dispatch_to(window.map(|w| w.windowNumber()), ev);
    }

    /// The pointer is at this point of a slider's window, with the slider in
    /// hand. (Its ends are half its height from the edges.)
    pub fn slide(&self, at: NSPoint, done: bool) {
        let (x, size) = (self.convertPoint_fromView(at, None).x, self.bounds().size);
        self.send(Event::Opacity(((x - size.height / 2.0) / (size.width - size.height).max(1.0)).clamp(0.0, 1.0), done));
    }

    fn step(&self, by: f64) -> bool {
        let slides = self.role() == Role::SpaceOpacity;
        if slides {
            self.send(Event::Opacity((self.arg() as f64 / 100.0 + by).clamp(0.0, 1.0), true));
        }
        slides
    }

    pub fn new(mtm: MainThreadMarker, role: Role, arg: u32) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars {
            role: Cell::new(role),
            arg: Cell::new(arg),
            on: Cell::new(false),
            area: RefCell::new(None),
        });
        let v: Retained<Self> = unsafe { msg_send![super(this), init] };
        v.setWantsLayer(true);
        v
    }

    pub fn role(&self) -> Role {
        self.ivars().role.get()
    }

    pub fn arg(&self) -> u32 {
        self.ivars().arg.get()
    }

    pub fn set_arg(&self, arg: u32) {
        self.ivars().arg.set(arg);
    }

    pub fn is_on(&self) -> bool {
        self.ivars().on.get()
    }

    pub fn set_on(&self, on: bool) {
        self.ivars().on.set(on);
    }

    /// What VoiceOver calls this kind of control; none if it is not one.
    fn ax_role(&self) -> Option<&'static NSString> {
        Some(unsafe {
            match self.role() {
                Role::None | Role::Scrim | Role::SideEdge | Role::SidePeek | Role::SpaceBar | Role::SideResize | Role::SplitResize => return None,
                // As in Safari and Finder: one of a group, of which one is on.
                Role::Tab | Role::Space | Role::SpaceColor | Role::SpaceInk | Role::SpacePages => NSAccessibilityRadioButtonRole,
                Role::Folder => NSAccessibilityDisclosureTriangleRole,
                Role::ExtSwitch => NSAccessibilityCheckBoxRole,
                Role::SpaceOpacity => NSAccessibilitySliderRole,
                _ => NSAccessibilityButtonRole,
            }
        })
    }

    /// Its name: the text in it, or what its icon means.
    fn spoken(&self) -> Option<String> {
        let mut texts = self.subviews().iter().filter_map(|v| v.downcast_ref::<NSTextField>().map(|t| t.stringValue().to_string())).filter(|t| !t.is_empty()).collect::<Vec<_>>();
        Some(match self.role() {
            Role::TabClose => "Close tab".into(),
            Role::TabSound => if self.ivars().on.get() { "Unmute tab" } else { "Mute tab" }.into(),
            Role::NewTab => "New tab".into(),
            Role::Back => "Back".into(),
            Role::Forward => "Forward".into(),
            Role::Reload => "Reload".into(),
            Role::Address => texts.pop().map_or("Address".into(), |t| format!("Address: {t}")),
            Role::PaletteHint => "Search tabs, commands and history".into(),
            Role::SpaceAdd => "New space".into(),
            Role::FolderAdd => "New folder".into(),
            Role::SpaceOpacity => "Opacity".into(),
            // (The first is its symbol.)
            Role::Row => texts.get(1..).filter(|t| !t.is_empty())?.join(", "),
            Role::ExtRow => texts.join(", "),
            // The shortcut beside a tab's title is left out.
            _ => texts.into_iter().next()?,
        })
    }
}

#[allow(deprecated)]
fn resize_cursor() -> Retained<NSCursor> {
    NSCursor::resizeLeftRightCursor()
}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w.max(0.0), h.max(0.0)))
}

/// 0xRRGGBB plus alpha.
pub fn rgb(hex: u32, alpha: f64) -> Retained<NSColor> {
    let c = |shift: u32| ((hex >> shift) & 0xFF) as f64 / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), alpha)
}

pub fn white(alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, alpha)
}

pub fn set_bg(view: &NSView, color: &NSColor) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setBackgroundColor(Some(&color.CGColor()));
    }
}

pub fn set_radius(view: &NSView, radius: f64) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(radius);
        layer.setCornerCurve(unsafe { objc2_quartz_core::kCACornerCurveContinuous });
    }
}

pub fn set_border(view: &NSView, color: &NSColor, width: f64) {
    if let Some(layer) = view.layer() {
        layer.setBorderColor(Some(&color.CGColor()));
        layer.setBorderWidth(width);
    }
}

/// Round only one end of a view, where another one continues it.
pub fn set_ends(view: &NSView, left: bool, right: bool) {
    use objc2_quartz_core::CACornerMask as C;
    let mut ends = C::empty();
    if left {
        ends |= C::LayerMinXMinYCorner | C::LayerMinXMaxYCorner;
    }
    if right {
        ends |= C::LayerMaxXMinYCorner | C::LayerMaxXMaxYCorner;
    }
    if let Some(layer) = view.layer() {
        layer.setMaskedCorners(ends);
    }
}

pub fn font(size: f64, mono: bool, medium: bool) -> Retained<NSFont> {
    let weight = unsafe { if medium { NSFontWeightMedium } else { NSFontWeightRegular } };
    if mono {
        NSFont::monospacedSystemFontOfSize_weight(size, weight)
    } else {
        NSFont::systemFontOfSize_weight(size, weight)
    }
}

pub fn label(mtm: MainThreadMarker, text: &str, f: &NSFont, color: &NSColor) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(f));
    l.setTextColor(Some(color));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l.setSelectable(false);
    l
}

/// Setting the same text again would measure and draw it again.
pub fn set_text(l: &NSTextField, text: &str) {
    let text = NSString::from_str(text);
    if !l.stringValue().isEqualToString(&text) {
        l.setStringValue(&text);
    }
}

/// Have VoiceOver say something that happened, if it is on.
pub fn say(window: &NSWindow, text: &str) {
    if text.is_empty() || !NSWorkspace::sharedWorkspace().isVoiceOverEnabled() {
        return;
    }
    let text = NSString::from_str(text);
    let urgent = NSNumber::new_isize(NSAccessibilityPriorityLevel::High.0);
    unsafe {
        let info = NSDictionary::from_slices(&[NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey], &[&*text as &AnyObject, &*urgent as &AnyObject]);
        NSAccessibilityPostNotificationWithUserInfo(window, NSAccessibilityAnnouncementRequestedNotification, Some(&info));
    }
}

pub fn set_image(view: &NSImageView, image: Option<&NSImage>) {
    if view.image().as_deref().map(std::ptr::from_ref) != image.map(std::ptr::from_ref) {
        view.setImage(image);
    }
}

/// How tall a label's line is. Measuring text is slow, and all plain text in
/// one font is equally tall (emoji and other scripts may not be).
fn line_height(l: &NSTextField) -> f64 {
    thread_local! {
        static HEIGHTS: RefCell<Vec<(Retained<NSFont>, f64)>> = const { RefCell::new(Vec::new()) };
    }
    let Some(font) = l.font().filter(|_| l.stringValue().canBeConvertedToEncoding(NSASCIIStringEncoding)) else { return l.fittingSize().height };
    if let Some(h) = HEIGHTS.with_borrow(|all| all.iter().find(|(f, _)| Retained::as_ptr(f) == Retained::as_ptr(&font)).map(|(_, h)| *h)) {
        return h;
    }
    let h = l.fittingSize().height;
    HEIGHTS.with_borrow_mut(|all| all.push((font, h)));
    h
}

/// Place a single-line label vertically centred on `cy`.
pub fn place(l: &NSTextField, x: f64, cy: f64, w: f64) {
    let h = line_height(l);
    l.setFrame(rect(x, (cy - h / 2.0).round(), w, h));
}

/// An SF Symbol, tinted.
pub fn symbol(mtm: MainThreadMarker, name: &'static str, size: f64, color: &NSColor) -> Retained<NSImageView> {
    let view = NSImageView::new(mtm);
    if let Some(img) = symbol_image(name, size) {
        view.setImage(Some(&img));
    }
    view.setContentTintColor(Some(color));
    view.setImageScaling(NSImageScaling::ScaleNone);
    view
}

/// The same image each time, as looking one up is slow.
pub fn symbol_image(name: &'static str, size: f64) -> Option<Retained<NSImage>> {
    thread_local! {
        static SYMBOLS: RefCell<HashMap<(&'static str, u64), Retained<NSImage>>> = RefCell::default();
    }
    let key = (name, size.to_bits());
    if let Some(image) = SYMBOLS.with_borrow(|all| all.get(&key).cloned()) {
        return Some(image);
    }
    let image = make_symbol(name, size)?;
    SYMBOLS.with_borrow_mut(|all| all.insert(key, image.clone()));
    Some(image)
}

fn make_symbol(name: &str, size: f64) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, unsafe { NSFontWeightMedium });
    img.imageWithSymbolConfiguration(&cfg)
}

/// A small square button holding one symbol.
pub fn icon_button(mtm: MainThreadMarker, role: Role, name: &'static str, size: f64, color: &NSColor) -> (Retained<DimView>, Retained<NSImageView>) {
    let b = DimView::new(mtm, role, 0);
    set_radius(&b, 6.0);
    let img = symbol(mtm, name, size, color);
    b.addSubview(&img);
    (b, img)
}
