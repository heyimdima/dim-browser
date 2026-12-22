//! Native building blocks: one clickable/hoverable NSView subclass plus
//! small helpers for colors, labels and symbols.

use crate::app::{Event, dispatch_to};
use objc2::rc::Retained;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

/// What a view does when clicked. `None` is a plain container.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    None,
    Tab,
    TabClose,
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
}

pub struct ViewIvars {
    role: Cell<Role>,
    arg: Cell<u32>,
    area: RefCell<Option<Retained<NSTrackingArea>>>,
}

thread_local! {
    /// The tab being pressed or dragged: (window number, tab id).
    pub static TAB_PRESS: Cell<Option<(isize, u32)>> = const { Cell::new(None) };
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
            let hit: *const NSView = unsafe { msg_send![super(self), hitTest: point] };
            if hit.is_null() || self.role() == Role::None {
                return hit;
            }
            let child = unsafe { &*hit };
            if let Some(v) = child.downcast_ref::<DimView>() {
                if v.role() != Role::None {
                    return hit;
                }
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
            self.send(Event::Click(self.role(), self.arg()));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.role() == Role::SideResize {
                self.send(Event::Drag(event.locationInWindow().x, false));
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
            } else if self.role() == Role::Tab {
                // Ended by the app-wide monitor.
            } else {
                let _: () = unsafe { msg_send![super(self), mouseUp: event] };
            }
        }

        // The resize handle shows the left-right resize cursor.
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            if self.role() == Role::SideResize {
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
    }
);

impl DimView {
    /// Send an event tagged with the window this view is in.
    fn send(&self, ev: Event) {
        dispatch_to(self.window().map(|w| w.windowNumber()), ev);
    }

    pub fn new(mtm: MainThreadMarker, role: Role, arg: u32) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars {
            role: Cell::new(role),
            arg: Cell::new(arg),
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

pub fn set_text(l: &NSTextField, text: &str) {
    l.setStringValue(&NSString::from_str(text));
}

/// Place a single-line label vertically centred on `cy`.
pub fn place(l: &NSTextField, x: f64, cy: f64, w: f64) {
    let h = l.fittingSize().height;
    l.setFrame(rect(x, (cy - h / 2.0).round(), w, h));
}

/// An SF Symbol, tinted.
pub fn symbol(mtm: MainThreadMarker, name: &str, size: f64, color: &NSColor) -> Retained<NSImageView> {
    let view = NSImageView::new(mtm);
    if let Some(img) = symbol_image(name, size) {
        view.setImage(Some(&img));
    }
    view.setContentTintColor(Some(color));
    view.setImageScaling(NSImageScaling::ScaleNone);
    view
}

pub fn symbol_image(name: &str, size: f64) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, unsafe { NSFontWeightMedium });
    img.imageWithSymbolConfiguration(&cfg)
}

/// A small square button holding one symbol.
pub fn icon_button(mtm: MainThreadMarker, role: Role, name: &str, size: f64, color: &NSColor) -> (Retained<DimView>, Retained<NSImageView>) {
    let b = DimView::new(mtm, role, 0);
    set_radius(&b, 6.0);
    let img = symbol(mtm, name, size, color);
    b.addSubview(&img);
    (b, img)
}
