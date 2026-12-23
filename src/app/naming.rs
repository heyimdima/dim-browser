//! Naming a folder or a space where it is: a field over its name.

use super::*;

/// What is being named.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Named {
    /// By id.
    Folder(u32),
    /// By place.
    Space(usize),
}

/// The tags of these fields start here; which one it is comes on top.
pub const NAMING: isize = 1 << 40;
const SPACES: isize = 1 << 32;

impl Named {
    pub(super) fn tag(self) -> isize {
        NAMING + match self {
            Named::Folder(id) => id as isize,
            Named::Space(i) => SPACES + i as isize,
        }
    }
}

impl App {
    /// Edit a name in place. Return or a click elsewhere keeps it, Escape
    /// does not.
    pub(super) fn start_naming(&mut self, what: Named) {
        self.finish_naming(true);
        let (name, says, size) = match what {
            Named::Folder(id) => (self.w.folders.iter().find(|f| f.id == id).map(|f| &f.name), "Folder name", 12.0),
            Named::Space(i) => (self.w.spaces.get(i).map(|s| &s.name), "Space name", 11.5),
        };
        let Some(name) = name else { return };
        let field = NSTextField::new(self.mtm);
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&font(size, false, true)));
        field.setTextColor(Some(&self.tone(TEXT)));
        field.setUsesSingleLineMode(true);
        field.setAccessibilityLabel(Some(&ns(says)));
        if let Some(cell) = field.cell() {
            cell.setScrollable(true);
        }
        set_text(&field, name);
        field.setTag(what.tag());
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*self.handler))) };
        let parent: &NSView = match what {
            Named::Space(_) => &self.w.spacebar,
            Named::Folder(_) if self.config.vertical_tabs => &self.w.strip,
            Named::Folder(_) => &self.w.tabbar,
        };
        parent.addSubview(&field);
        // A hidden sidebar comes out for a folder in it.
        if matches!(what, Named::Folder(_)) && self.config.vertical_tabs && !self.config.sidebar_visible {
            self.w.peeking = true;
        }
        self.w.naming = Some((what, field.clone()));
        self.layout();
        field.scrollRectToVisible(field.bounds());
        self.w.window.makeFirstResponder(Some(&field));
        if let Some(editor) = field.currentEditor() {
            unsafe { editor.selectAll(None) };
        }
    }

    /// The hidden name keeps up with what is typed: it decides how wide a
    /// chip is.
    pub(super) fn name_typed(&mut self) {
        let Some((what, field)) = &self.w.naming else { return };
        let typed = field.stringValue().to_string();
        match *what {
            Named::Folder(id) => {
                if let Some(fi) = self.w.folders.iter().position(|f| f.id == id) {
                    set_text(&self.w.folder_views[fi].name, &typed);
                }
                if !self.config.vertical_tabs {
                    self.layout();
                }
            }
            Named::Space(i) => {
                if let Some(c) = self.w.space_chips.get(i) {
                    set_text(&c.name, &typed);
                }
                self.layout_spaces();
            }
        }
    }

    /// The name is typed; `keep` it or go back to the one before.
    pub(super) fn finish_naming(&mut self, keep: bool) {
        let Some((what, field)) = self.w.naming.take() else { return };
        let typed = field.stringValue().to_string();
        let typed = Some(typed.trim()).filter(|t| keep && !t.is_empty());
        // Back to the page, unless something else already has the keyboard.
        let focused = field.currentEditor().is_some();
        field.removeFromSuperview();
        if let (true, Some(web)) = (focused, self.page()) {
            self.w.window.makeFirstResponder(Some(web));
        }
        let (name, label, back) = match what {
            Named::Folder(id) => {
                let Some(fi) = self.w.folders.iter().position(|f| f.id == id) else { return };
                let fv = &self.w.folder_views[fi];
                (&mut self.w.folders[fi].name, &fv.name, &fv.row)
            }
            Named::Space(i) => {
                let (Some(space), Some(c)) = (self.w.spaces.get_mut(i), self.w.space_chips.get(i)) else { return };
                (&mut space.name, &c.name, &c.chip)
            }
        };
        if let Some(typed) = typed {
            *name = typed.to_string();
        }
        set_text(label, name);
        label.setHidden(false);
        set_border(back, &rgb(0, 0.0), 0.0);
        self.layout();
        self.save_session();
    }

    /// Lay the field over the name it stands for.
    pub(super) fn layout_naming(&self) {
        let Some((what, field)) = &self.w.naming else { return };
        let (back, label) = match *what {
            Named::Folder(id) => {
                let Some(fi) = self.w.folders.iter().position(|f| f.id == id) else { return };
                (&self.w.folder_views[fi].row, &self.w.folder_views[fi].name)
            }
            Named::Space(i) => {
                let Some(c) = self.w.space_chips.get(i) else { return };
                (&c.chip, &c.name)
            }
        };
        let (row, name) = (back.frame(), label.frame());
        label.setHidden(true);
        // (In whole pixels, or one side comes out thinner.)
        let scale = self.w.window.backingScaleFactor();
        set_border(back, &rgb(ACCENT, 1.0), (1.5 * scale).round() / scale);
        // (An editable field sets its text 2 points in, like a label.)
        field.setFrame(rect(row.origin.x + name.origin.x, row.origin.y + name.origin.y, name.size.width + 4.0, name.size.height));
    }
}
