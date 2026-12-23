//! Spaces, their chips in the top bar and their menu.

use super::*;

pub(super) const SPACE_COLORS: &[(&str, u32)] = &[
    ("Blue", 0x74A7FF),
    ("Red", 0xF2777A),
    ("Orange", 0xF99157),
    ("Yellow", 0xFFCC66),
    ("Green", 0x99CC99),
    ("Teal", 0x66CCCC),
    ("Purple", 0xCC99CC),
    ("Gray", 0xA0A8B8),
];

/// A named, colored group of tabs (Work, Personal, …).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct SpaceDef {
    pub(super) name: String,
    pub(super) color: u32,
    /// Its theme, if one was painted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ink: Option<InkDef>,
}

impl SpaceDef {
    /// The space a new window starts with.
    pub(super) fn home() -> Self {
        Self { name: "Home".into(), color: SPACE_COLORS[0].1, ink: None }
    }
}

/// What the items of the right-click menus and the Spaces menu do (their
/// tags).
pub mod pick {
    pub const NEXT_SPACE: isize = 1;
    pub const PREV_SPACE: isize = 2;
    pub const NEW_SPACE: isize = 3;
    pub const NEW_FOLDER: isize = 4;
    // About a space.
    pub const RENAME_SPACE: isize = 10;
    pub const DELETE_SPACE: isize = 11;
    pub const INK: isize = 12;
    pub const REMOVE_INK: isize = 13;
    pub const COLOR: isize = 14;
    // About a tab.
    pub const CLOSE_TAB: isize = 20;
    pub const LEAVE_FOLDER: isize = 21;
    pub const FOLDER_WITH_TAB: isize = 22;
    pub const TO_SPACE: isize = 23;
    pub const TO_WINDOW: isize = 24;
    pub const TO_NEW_WINDOW: isize = 25;
    // About a folder.
    pub const RENAME_FOLDER: isize = 30;
    pub const DELETE_FOLDER: isize = 31;
}

/// Where space `k` is once space `gone` was deleted. Its tabs and folders
/// go to the neighbour on the left, or for the first one on the right.
fn after_delete(gone: usize, k: usize) -> usize {
    if k > gone || (k == gone && gone > 0) { k - 1 } else { k }
}

pub(super) struct SpaceChip {
    pub(super) chip: Retained<DimView>,
    pub(super) dot: Retained<NSView>,
    pub(super) name: Retained<NSTextField>,
}

impl App {
    pub(super) fn prompt(&self, title: &str, current: &str) -> Option<String> {
        let alert = NSAlert::new(self.mtm);
        alert.setMessageText(&ns(title));
        alert.addButtonWithTitle(ns_string!("OK"));
        alert.addButtonWithTitle(ns_string!("Cancel"));
        let field = NSTextField::textFieldWithString(&ns(current), self.mtm);
        field.setFrame(rect(0.0, 0.0, 240.0, 24.0));
        alert.setAccessoryView(Some(&field));
        alert.window().setInitialFirstResponder(Some(&field));
        (alert.runModal() == NSAlertFirstButtonReturn).then(|| field.stringValue().to_string())
    }

    pub(super) fn rebuild_space_chips(&mut self) {
        for c in self.w.space_chips.drain(..) {
            c.chip.removeFromSuperview();
        }
        for (i, s) in self.w.spaces.iter().enumerate() {
            let chip = DimView::new(self.mtm, Role::Space, i as u32);
            let dot = NSView::new(self.mtm);
            dot.setWantsLayer(true);
            let name = label(self.mtm, &s.name, &font(11.5, false, true), &self.tone(TEXT));
            chip.addSubview(&dot);
            chip.addSubview(&name);
            self.w.spacebar.addSubview(&chip);
            self.w.space_chips.push(SpaceChip { chip, dot, name });
        }
    }

    /// Dots when idle; named chips (and a +) while the mouse is on the bar.
    /// The spaces in the top bar: a chip for each (dot and name), then +.
    pub(super) fn layout_spaces(&self) {
        let bar = self.w.spacebar.bounds().size;
        let (h, gap) = (20.0, 4.0);
        let widths: Vec<f64> = self.w.space_chips.iter().map(|c| 8.0 + 8.0 + 6.0 + c.name.fittingSize().width.ceil() + 8.0).collect();
        let total: f64 = widths.iter().sum::<f64>() + gap * widths.len() as f64 + 22.0;
        // Centred on the window, not on the bar (which starts after the
        // traffic lights).
        let window_w = bar.width + 84.0;
        let mut x = ((window_w - total) / 2.0 - 84.0).max(4.0).round();
        let y = ((bar.height - h) / 2.0).round();
        for (i, c) in self.w.space_chips.iter().enumerate() {
            let active = i == self.w.space;
            // A dragged tab held over a space: that is where it will land.
            let target = self.w.drop_space == Some(i);
            let color = self.w.spaces.get(i).map(|s| s.color).unwrap_or(MUTED);
            c.chip.set_on(active);
            c.chip.setFrame(rect(x, y, widths[i], h));
            set_radius(&c.chip, h / 2.0);
            if target {
                set_bg(&c.chip, &rgb(color, 0.34));
            } else {
                set_bg(&c.chip, &self.wash(if active { 0.12 } else { 0.0 }));
            }
            c.dot.setFrame(rect(8.0, (h - 8.0) / 2.0, 8.0, 8.0));
            set_radius(&c.dot, 4.0);
            // The current space is lit; the others are dimmed.
            set_bg(&c.dot, &rgb(color, if active || target { 1.0 } else { 0.6 }));
            c.name.setHidden(false);
            c.name.setTextColor(Some(&self.tone(if active || target { TEXT } else { MUTED })));
            place(&c.name, 22.0, h / 2.0, widths[i] - 28.0);
            x += widths[i] + gap;
        }
        self.w.space_add.setHidden(false);
        self.w.space_add.setFrame(rect(x, y, 22.0, h));
        self.w.space_add_icon.setFrame(rect(0.0, 0.0, 22.0, h));
    }

    pub(super) fn switch_space(&mut self, i: usize) {
        if i >= self.w.spaces.len() || i == self.w.space {
            return;
        }
        self.close_ink();
        self.finish_naming(true);
        let forward = i > self.w.space;
        self.w.space = i;
        let last = self.w.space_last.get(&i).and_then(|id| self.index_of(*id)).filter(|&t| self.w.tabs[t].space == i);
        match last.or_else(|| self.w.tabs.iter().position(|t| t.space == i)) {
            Some(t) => self.activate(t),
            None => {
                // An empty space starts with a fresh tab.
                let t = self.insert_tab(None);
                self.activate(t);
                self.show_start_page();
            }
        }
        // The spaces' colors fade over; the incoming page and tabs slide in a
        // short way from the side they came from, fading up. The tabs are in
        // place before that: a new one would grow out of the corner.
        self.animated(|a| a.layout_spaces());
        self.layout();
        if self.motion() {
            let shift = if forward { 28.0 } else { -28.0 };
            if let Some(web) = self.page() {
                Self::glide(web, shift, true);
            }
            let strip: &NSView = if self.config.vertical_tabs { &self.w.strip } else { &self.w.tabbar };
            Self::glide(strip, shift / 2.0, true);
        }
        self.save_session();
    }

    pub(super) fn new_space(&mut self, name: &str) {
        let color = SPACE_COLORS[self.w.spaces.len() % SPACE_COLORS.len()].1;
        let name = if name.trim().is_empty() { format!("Space {}", self.w.spaces.len() + 1) } else { name.trim().to_string() };
        self.w.spaces.push(SpaceDef { name, color, ink: None });
        let was: Vec<f64> = self.w.space_chips.iter().map(|c| c.chip.frame().origin.x).collect();
        let add = self.w.space_add.frame().origin.x;
        self.rebuild_space_chips();
        // The chips are new views: put them in place before anything is
        // animated, or they would all fly in from the bar's left end.
        self.layout_spaces();
        if self.motion() {
            // The others make room, and the new one fades in where it stays.
            for (i, c) in self.w.space_chips.iter().enumerate() {
                match was.get(i) {
                    Some(x) => Self::glide(&c.chip, x - c.chip.frame().origin.x, false),
                    None => Self::glide(&c.chip, 0.0, true),
                }
            }
            Self::glide(&self.w.space_add, add - self.w.space_add.frame().origin.x, false);
        }
        self.switch_space(self.w.spaces.len() - 1);
    }

    pub(super) fn delete_space(&mut self, i: usize) {
        if self.w.spaces.len() < 2 || i >= self.w.spaces.len() {
            return;
        }
        self.close_ink();
        // Its tabs move to the neighbouring space rather than being closed.
        for tab in &mut self.w.tabs {
            tab.space = after_delete(i, tab.space);
        }
        for f in &mut self.w.folders {
            f.space = after_delete(i, f.space);
        }
        let gone = self.w.spaces.remove(i);
        // Each space still remembers its tab; the neighbour keeps its own.
        let own = self.w.space_last.remove(&i);
        self.w.space_last = self.w.space_last.drain().map(|(k, tab)| (after_delete(i, k), tab)).collect();
        if let Some(tab) = own {
            self.w.space_last.entry(after_delete(i, i)).or_insert(tab);
        }
        self.w.drop_space = None;
        self.w.space = self.w.tabs.get(self.w.active).map(|t| t.space).unwrap_or(0);
        self.rebuild_space_chips();
        self.layout();
        self.save_session();
        if let Some(ink) = &gone.ink {
            self.drop_ink(ink);
        }
    }

    pub(super) fn rename_space(&mut self, i: usize, name: &str) {
        if let (Some(s), false) = (self.w.spaces.get_mut(i), name.trim().is_empty()) {
            s.name = name.trim().to_string();
            if let Some(c) = self.w.space_chips.get(i) {
                set_text(&c.name, &s.name);
            }
            self.layout_spaces();
            self.save_session();
        }
    }

    /// An item of a right-click menu. It carries what it is about and the
    /// window that is in, which need not be the one in front.
    pub(super) fn pick_item(&self, title: &str, code: isize, id: u32, arg: isize) -> Retained<NSMenuItem> {
        let it = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(self.mtm), &ns(title), Some(sel!(spaceMenu:)), ns_string!("")) };
        unsafe { it.setTarget(Some(&self.handler)) };
        it.setTag(code);
        let about = ns(&format!("{} {id} {arg}", self.w.id));
        unsafe { it.setRepresentedObject(Some(&about)) };
        it
    }

    /// Show a right-click menu. Tests look at it without opening it.
    pub(super) fn pop_up(&mut self, menu: Retained<NSMenu>, at: NSPoint, view: &NSView) {
        if self.test {
            self.context_menu = Some(menu);
        } else {
            menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(view));
        }
    }

    /// Right-click on a space: rename, recolor, delete.
    pub(super) fn space_context_menu(&mut self, i: usize) {
        let (Some(chip), Some(space)) = (self.w.space_chips.get(i).map(|c| c.chip.clone()), self.w.spaces.get(i)) else { return };
        let menu = NSMenu::new(self.mtm);
        let add = |title: &str, code: isize| menu.addItem(&self.pick_item(title, code, i as u32, 0));
        let rule = || menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        add("Rename…", pick::RENAME_SPACE);
        add("Ink Theme…", pick::INK);
        if space.ink.is_some() {
            add("Remove Ink Theme", pick::REMOVE_INK);
        }
        rule();
        for (c, (name, color)) in SPACE_COLORS.iter().enumerate() {
            let swatch = NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("circle.fill"), None).and_then(|img| {
                let colors = NSArray::from_retained_slice(&[rgb(*color, 1.0)]);
                img.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPaletteColors(&colors))
            });
            let it = self.pick_item(name, pick::COLOR, i as u32, c as isize);
            it.setImage(swatch.as_deref());
            it.setState(if space.color == *color { 1 } else { 0 });
            menu.addItem(&it);
        }
        rule();
        add("New Space", pick::NEW_SPACE);
        if self.w.spaces.len() > 1 {
            add("Delete Space", pick::DELETE_SPACE);
        }
        self.pop_up(menu, NSPoint::new(0.0, chip.bounds().size.height + 6.0), &chip);
    }

    /// Something was chosen in one of those menus, or in the Spaces menu.
    /// `id` is the space's place, or the tab's or folder's id.
    pub(super) fn picked(&mut self, code: isize, id: u32, arg: isize) {
        let (space, n) = (id as usize, self.w.spaces.len());
        let tab = self.index_of(id);
        match (code, tab) {
            (pick::NEXT_SPACE, _) => self.switch_space((self.w.space + 1) % n.max(1)),
            (pick::PREV_SPACE, _) => self.switch_space((self.w.space + n.max(1) - 1) % n.max(1)),
            (pick::NEW_SPACE, _) => self.new_space(""),
            (pick::NEW_FOLDER, _) => {
                let f = self.new_folder("");
                self.name_folder(f);
            }
            (pick::RENAME_SPACE, _) => {
                let Some(current) = self.w.spaces.get(space).map(|s| s.name.clone()) else { return };
                if let Some(name) = self.prompt("Rename Space", &current) {
                    self.rename_space(space, &name);
                }
            }
            (pick::DELETE_SPACE, _) => self.delete_space(space),
            (pick::INK, _) => {
                self.switch_space(space);
                self.open_ink();
            }
            (pick::REMOVE_INK, _) => self.remove_ink(space),
            (pick::COLOR, _) => {
                if let (Some(s), Some(color)) = (self.w.spaces.get_mut(space), SPACE_COLORS.get(arg as usize)) {
                    s.color = color.1;
                    self.layout_spaces();
                    self.save_session();
                }
            }
            (pick::CLOSE_TAB, Some(t)) => self.remove_tab(t),
            (pick::LEAVE_FOLDER, Some(t)) => {
                self.set_folder(t, None);
                self.layout();
                self.save_session();
            }
            (pick::FOLDER_WITH_TAB, Some(t)) => {
                let f = self.new_folder("");
                self.set_folder(t, Some(f));
                self.layout();
                self.save_session();
                self.name_folder(f);
            }
            (pick::TO_SPACE, Some(t)) => self.move_tab_to_space(t, arg as usize),
            (pick::TO_WINDOW, Some(t)) => self.move_tab_to_window(t, Some(arg)),
            (pick::TO_NEW_WINDOW, Some(t)) => self.move_tab_to_window(t, None),
            (pick::RENAME_FOLDER, _) => self.name_folder(id),
            (pick::DELETE_FOLDER, _) => self.delete_folder(id),
            _ => {}
        }
    }

    /// Whether this is a browser window with more than one space.
    pub(super) fn has_spaces(&self, window: isize) -> bool {
        std::iter::once(&self.w).chain(&self.others).any(|w| w.window.windowNumber() == window && w.spaces.len() > 1)
    }

    /// One switch per swipe: accumulate until it is clearly horizontal.
    pub(super) fn space_scroll(&mut self, dx: f64, began: bool, gesture: bool, momentum: bool) {
        if momentum || self.w.spaces.len() < 2 {
            return;
        }
        if gesture {
            if began {
                self.w.swipe = 0.0;
                self.w.swiped = false;
            }
            self.w.swipe += dx;
            if self.w.swiped || self.w.swipe.abs() < 36.0 {
                return;
            }
            self.w.swiped = true;
        } else {
            // A mouse wheel has no gesture: one step per notch, rate-limited.
            if dx.abs() < 1.0 || self.w.last_wheel.elapsed().as_millis() < 250 {
                return;
            }
            self.w.last_wheel = Instant::now();
            self.w.swipe = dx;
        }
        let n = self.w.spaces.len();
        // Fingers moving left, or a wheel scrolling down (both negative),
        // bring in the next space.
        let next = if self.w.swipe < 0.0 { (self.w.space + 1).min(n - 1) } else { self.w.space.saturating_sub(1) };
        let was = self.w.space;
        self.switch_space(next);
        if gesture && self.w.space != was {
            self.tap(NSHapticFeedbackPattern::LevelChange);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::after_delete;

    #[test]
    fn deleting_a_space_moves_the_ones_after_it() {
        let after = |gone| [0, 1, 2, 3].map(|k| after_delete(gone, k));
        // The first one's tabs join the second, which becomes the first.
        assert_eq!(after(0), [0, 0, 1, 2]);
        assert_eq!(after(1), [0, 0, 1, 2]);
        assert_eq!(after(3), [0, 1, 2, 2]);
    }
}
