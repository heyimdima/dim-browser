//! Folders, naming them in place, and dragging tabs.

use super::*;

/// A folder in a space's sidebar. Tabs kept in it behave like bookmarks:
/// closing one puts it back to sleep at its kept address.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct FolderDef {
    pub(super) id: u32,
    pub(super) name: String,
    pub(super) space: usize,
    pub(super) open: bool,
}

/// The field naming folder `id` has this tag plus `id`.
pub const NAMING: isize = 1 << 40;

pub(super) struct FolderView {
    pub(super) row: Retained<DimView>,
    pub(super) icon: Retained<NSImageView>,
    /// Open or closed, at the right end.
    pub(super) chevron: Retained<NSImageView>,
    pub(super) name: Retained<NSTextField>,
}

impl App {
    pub(super) fn rebuild_folder_views(&mut self) {
        for fv in self.w.folder_views.drain(..) {
            fv.row.removeFromSuperview();
        }
        for f in &self.w.folders {
            let row = DimView::new(self.mtm, Role::Folder, f.id);
            set_radius(&row, 7.0);
            let icon = symbol(self.mtm, "folder.fill", 11.0, &self.tone(MUTED));
            let chevron = symbol(self.mtm, "chevron.right", 8.5, &self.tone(FAINT));
            let name = label(self.mtm, &f.name, &font(12.0, false, true), &self.tone(if self.w.ink.tone.is_some() { TEXT } else { MUTED }));
            row.addSubview(&icon);
            row.addSubview(&chevron);
            row.addSubview(&name);
            self.w.strip.addSubview(&row);
            self.w.folder_views.push(FolderView { row, icon, chevron, name });
        }
        // Layout moves the rows to whichever tab strip is showing.
        self.w.pills_vertical = None;
    }

    pub(super) fn new_folder(&mut self, name: &str) -> u32 {
        let id = self.next_folder;
        self.next_folder += 1;
        let name = if name.trim().is_empty() { "New Folder".to_string() } else { name.trim().to_string() };
        self.w.folders.push(FolderDef { id, name, space: self.w.space, open: true });
        self.rebuild_folder_views();
        self.layout();
        self.save_session();
        id
    }

    pub(super) fn delete_folder(&mut self, id: u32) {
        for tab in &mut self.w.tabs {
            if tab.folder == Some(id) {
                tab.folder = None;
                tab.home = None;
            }
        }
        self.w.folders.retain(|f| f.id != id);
        self.rebuild_folder_views();
        self.layout();
        self.save_session();
    }

    /// Put a tab in a folder (keeping its current address) or take it out.
    pub(super) fn set_folder(&mut self, i: usize, folder: Option<u32>) {
        let Some(tab) = self.w.tabs.get_mut(i) else { return };
        // (A folder holds tabs of its own space only.)
        let fits = |f: u32| self.w.folders.iter().any(|d| d.id == f && d.space == tab.space);
        if tab.folder == folder || !folder.is_none_or(fits) {
            return;
        }
        tab.folder = folder;
        tab.home = folder.map(|_| tab.url.clone()).filter(|u| !u.is_empty());
        tab.home_title = folder.map(|_| tab.title.clone()).filter(|t| !t.is_empty());
        if let Some(f) = self.w.folders.iter_mut().find(|f| Some(f.id) == folder) {
            f.open = true;
        }
    }

    /// Live reorder while a tab is dragged; folders accept drops.
    pub(super) fn tab_drag(&mut self, id: u32, x: f64, y: f64, done: bool) {
        if done {
            self.w.drag_origin = None;
            if let Some(ghost) = self.w.drag_ghost.take() {
                self.w.window.removeChildWindow(&ghost);
                ghost.orderOut(None);
            }
            if let Some(i) = self.index_of(id) {
                self.w.tabs[i].view.pill.setAlphaValue(1.0);
            }
            if std::mem::take(&mut self.w.dragging) {
                // Dropped on a space in the top bar, or on another window?
                let inside = |p: NSPoint, f: NSRect, pad: f64| p.x >= f.origin.x - pad && p.x <= f.origin.x + f.size.width + pad && p.y >= f.origin.y - pad && p.y <= f.origin.y + f.size.height + pad;
                let chip = self.w.drop_space.take();
                if chip.is_some() {
                    self.layout_spaces();
                }
                let screen = self.w.window.convertPointToScreen(NSPoint::new(x, y));
                let other = if inside(screen, self.w.window.frame(), 0.0) { None } else { self.others.iter().find(|w| inside(screen, w.window.frame(), 0.0)).map(|w| w.id) };
                match (self.index_of(id), chip, other) {
                    (Some(i), Some(space), _) => self.move_tab_to_space(i, space),
                    (Some(i), None, Some(window)) => self.move_tab_to_window(i, Some(window)),
                    _ => self.save_session(),
                }
            }
            return;
        }
        let Some((ox, oy)) = self.w.drag_origin else {
            self.w.drag_origin = Some((x, y));
            return;
        };
        if !self.w.dragging && (x - ox).abs() < 5.0 && (y - oy).abs() < 5.0 {
            return;
        }
        self.w.dragging = true;
        let Some(i) = self.index_of(id) else { return };
        // The pointer carries a picture of the tab; its slot in the strip
        // is dimmed to show where it will land.
        let at = self.w.root.convertPoint_fromView(NSPoint::new(x, y), None);
        if self.w.drag_ghost.is_none() {
            let pill = &self.w.tabs[i].view.pill;
            let bounds = pill.bounds();
            if let Some(rep) = pill.bitmapImageRepForCachingDisplayInRect(bounds) {
                pill.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
                let image = NSImage::initWithSize(NSImage::alloc(), bounds.size);
                image.addRepresentation(&rep);
                let view = NSImageView::new(self.mtm);
                view.setImage(Some(&image));
                set_bg(&view, &rgb(0x2A2F3A, 1.0));
                set_radius(&view, 7.0);
                // The picture rides in a small window of its own, so it can
                // follow the pointer past the edges of this one.
                let frame = self.w.window.convertRectToScreen(pill.convertRect_toView(bounds, None));
                let ghost = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(self.mtm), frame, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false) };
                unsafe { ghost.setReleasedWhenClosed(false) };
                ghost.setOpaque(false);
                ghost.setBackgroundColor(Some(&NSColor::clearColor()));
                ghost.setHasShadow(false);
                ghost.setIgnoresMouseEvents(true);
                // See-through, so what it is held over stays readable.
                ghost.setAlphaValue(0.55);
                ghost.setContentView(Some(&view));
                // Hold it where it was grabbed (the mouse-down point).
                let down = self.w.window.convertPointToScreen(NSPoint::new(ox, oy));
                self.w.drag_grab = (down.x - frame.origin.x, down.y - frame.origin.y);
                unsafe { self.w.window.addChildWindow_ordered(&ghost, NSWindowOrderingMode::Above) };
                self.w.drag_ghost = Some(ghost);
            }
            self.w.tabs[i].view.pill.setAlphaValue(0.3);
        }
        if let Some(ghost) = &self.w.drag_ghost {
            let p = self.w.window.convertPointToScreen(NSPoint::new(x, y));
            ghost.setFrameOrigin(NSPoint::new(p.x - self.w.drag_grab.0, p.y - self.w.drag_grab.1));
        }
        // Held over the top bar, the space under the pointer lights up as
        // the place the tab will go; the tab strip is left alone meanwhile.
        // Past the window's edge nothing is a target.
        let size = self.w.root.bounds().size;
        let outside = at.x < 0.0 || at.y < 0.0 || at.x > size.width || at.y > size.height;
        let over_bar = !outside && at.y < self.w.title_h;
        let target = if over_bar {
            let p = self.w.spacebar.convertPoint_fromView(NSPoint::new(x, y), None);
            // Generous sideways, so a space is easy to hit.
            self.w.space_chips.iter().position(|c| {
                let f = c.chip.frame();
                p.x >= f.origin.x - 4.0 && p.x <= f.origin.x + f.size.width + 4.0
            })
        } else {
            None
        };
        if target != self.w.drop_space {
            self.w.drop_space = target;
            self.animated(|a| a.layout_spaces());
            if target.is_some() {
                self.tap(NSHapticFeedbackPattern::Alignment);
            }
        }
        if over_bar || outside {
            return;
        }
        let vertical = self.config.vertical_tabs;
        // Pointer along the tab strip's axis.
        let p = if vertical { self.w.strip.convertPoint_fromView(NSPoint::new(x, y), None).y } else { self.w.tabbar.convertPoint_fromView(NSPoint::new(x, y), None).x };
        let hit = self.w.rows.iter().find(|r| p >= r.0 && p < r.0 + r.1).map(|r| r.2);
        match hit {
            Some(RowTarget::Tab(other)) if other != id => {
                let Some(t) = self.index_of(other) else { return };
                let folder = self.w.tabs[t].folder;
                self.set_folder(i, folder);
                self.move_tab(i, t);
            }
            Some(RowTarget::Folder(f)) if self.w.tabs[i].folder != Some(f) => {
                self.set_folder(i, Some(f));
                let last = self.w.tabs.len() - 1;
                self.move_tab(i, last);
            }
            None => {
                // Past everything: a loose tab at the end.
                let bottom = self.w.rows.last().map(|r| r.0 + r.1).unwrap_or(0.0);
                if p < bottom || (self.w.tabs[i].folder.is_none() && i == self.w.tabs.len() - 1) {
                    return;
                }
                self.set_folder(i, None);
                let last = self.w.tabs.len() - 1;
                self.move_tab(i, last);
            }
            _ => return,
        }
        // The other tabs glide out of the way, with a tick for each slot.
        self.animated(|a| a.layout());
        self.tap(NSHapticFeedbackPattern::Alignment);
    }

    /// Name a folder where it stands: its name becomes a field, with all of
    /// it selected. Return, or a click elsewhere, keeps what was typed.
    pub(super) fn name_folder(&mut self, id: u32) {
        self.finish_naming(true);
        let Some(f) = self.w.folders.iter().find(|f| f.id == id) else { return };
        let field = NSTextField::new(self.mtm);
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&font(12.0, false, true)));
        field.setTextColor(Some(&self.tone(TEXT)));
        field.setUsesSingleLineMode(true);
        if let Some(cell) = field.cell() {
            cell.setScrollable(true);
        }
        set_text(&field, &f.name);
        field.setTag(NAMING + id as isize);
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*self.handler))) };
        let parent: &NSView = if self.config.vertical_tabs { &self.w.strip } else { &self.w.tabbar };
        parent.addSubview(&field);
        // A hidden sidebar comes out for it.
        if self.config.vertical_tabs && !self.config.sidebar_visible {
            self.w.peeking = true;
        }
        self.w.naming = Some((id, field.clone()));
        self.layout();
        field.scrollRectToVisible(field.bounds());
        self.w.window.makeFirstResponder(Some(&field));
        if let Some(editor) = field.currentEditor() {
            unsafe { editor.selectAll(None) };
        }
    }

    pub(super) fn finish_naming(&mut self, keep: bool) {
        let Some((id, field)) = self.w.naming.take() else { return };
        let typed = field.stringValue().to_string();
        // Back to the page, unless something else already has the keyboard.
        let focused = field.currentEditor().is_some();
        field.removeFromSuperview();
        if let (true, Some(web)) = (focused, self.page()) {
            self.w.window.makeFirstResponder(Some(web));
        }
        let Some(fi) = self.w.folders.iter().position(|f| f.id == id) else { return };
        if keep && !typed.trim().is_empty() {
            self.w.folders[fi].name = typed.trim().to_string();
        }
        let fv = &self.w.folder_views[fi];
        set_text(&fv.name, &self.w.folders[fi].name);
        fv.name.setHidden(false);
        set_border(&fv.row, &rgb(0, 0.0), 0.0);
        self.layout();
        self.save_session();
    }

    pub(super) fn rename_folder(&mut self, id: u32, name: &str) {
        if name.trim().is_empty() {
            return;
        }
        if let Some(fi) = self.w.folders.iter().position(|f| f.id == id) {
            self.w.folders[fi].name = name.trim().to_string();
            set_text(&self.w.folder_views[fi].name, name.trim());
            self.layout();
            self.save_session();
        }
    }

    /// Right-click menus for tabs and folders.
    pub(super) fn item_context_menu(&mut self, role: Role, id: u32) {
        let menu = NSMenu::new(self.mtm);
        let add = |menu: &NSMenu, title: &str, code: isize, arg: isize| menu.addItem(&self.pick_item(title, code, id, arg));
        let rule = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        let view: Retained<NSView> = if role == Role::Folder {
            add(&menu, "Rename Folder", pick::RENAME_FOLDER, 0);
            add(&menu, "Delete Folder", pick::DELETE_FOLDER, 0);
            let Some(fi) = self.w.folders.iter().position(|f| f.id == id) else { return };
            Retained::into_super(self.w.folder_views[fi].row.clone())
        } else {
            let Some(i) = self.index_of(id) else { return };
            if self.w.tabs[i].folder.is_some() {
                add(&menu, "Remove from Folder", pick::LEAVE_FOLDER, 0);
            }
            add(&menu, "New Folder with This Tab", pick::FOLDER_WITH_TAB, 0);
            rule(&menu);
            // "Move To ▸": the other spaces of this window, then windows.
            let moves = NSMenu::new(self.mtm);
            let here = self.w.tabs[i].space;
            for (n, space) in self.w.spaces.iter().enumerate().filter(|(n, _)| *n != here) {
                add(&moves, &space.name, pick::TO_SPACE, n as isize);
            }
            if moves.numberOfItems() > 0 {
                rule(&moves);
            }
            for w in self.others.iter().filter(|w| w.private == self.w.private) {
                let shown = w.tabs.get(w.active).map(|t| t.title.as_str()).filter(|t| !t.is_empty()).unwrap_or("New Tab");
                add(&moves, &format!("Window with “{}”", palette::truncate(shown, 40)), pick::TO_WINDOW, w.id);
            }
            add(&moves, "New Window", pick::TO_NEW_WINDOW, 0);
            let holder = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(self.mtm), ns_string!("Move To"), None, ns_string!("")) };
            holder.setSubmenu(Some(&moves));
            menu.addItem(&holder);
            rule(&menu);
            add(&menu, "Close Tab", pick::CLOSE_TAB, 0);
            Retained::into_super(self.w.tabs[i].view.pill.clone())
        };
        self.pop_up(menu, NSPoint::new(12.0, view.bounds().size.height), &view);
    }
}
