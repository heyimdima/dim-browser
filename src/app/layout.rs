//! Where everything goes in the window, and painting it.

use super::*;

/// How wide a tab's title may be: up to its key, and to the speaker if there
/// is one. (Half a row has no room for the key, just for the × in its place.)
fn title_w(pill_w: f64, sound: bool, half: bool) -> f64 {
    pill_w - 30.0 - if half { 24.0 } else { 34.0 } - if sound { 20.0 } else { 0.0 }
}

/// The middle of the icon, in a tab this wide.
fn icon_x(w: f64) -> f64 {
    if w < 72.0 { w / 2.0 } else { 16.0 }
}

/// Where a tab's icon goes: smaller while the ring is around it.
fn icon_place(v: &TabView) -> NSRect {
    let size = v.pill.frame().size;
    let s = if v.marks.loading() { 11.0 } else { 16.0 };
    rect(icon_x(size.width) - s / 2.0, (size.height - s) / 2.0, s, s)
}

/// Lay out one tab pill and its parts.
pub(super) fn place_pill(v: &TabView, x: f64, y: f64, w: f64, h: f64, hint: &str) {
    v.pill.setHidden(false);
    v.pill.setFrame(rect(x, y, w, h));
    let compact = w < 72.0;
    v.icon.setFrame(icon_place(v));
    v.marks.center(NSPoint::new(icon_x(w), h / 2.0));
    v.title.setHidden(compact);
    place(&v.title, 30.0, h / 2.0, title_w(w, !v.sound.isHidden(), v.look.borrow().as_ref().is_some_and(|l| l.half.is_some())));
    v.sound.setFrame(rect(w - 34.0 - 19.0, (h - 18.0) / 2.0, 20.0, 18.0));
    place(&v.hint, w - 32.0, h / 2.0, 28.0);
    v.close.setFrame(rect(w - 23.0, (h - 18.0) / 2.0, 18.0, 18.0));
    set_text(&v.hint, hint);
}

/// How much of their row in the sidebar the active one of two has.
const WIDE: f64 = 0.58;

/// The key that shows a tab, for the first eight.
fn hint(shown: &[usize], tab: usize) -> String {
    shown.iter().position(|&o| o == tab).filter(|p| *p < 8).map(|p| format!("⌘{}", p + 1)).unwrap_or_default()
}

impl App {
    /// Outline the floating sidebar: straight down its right edge, with the
    /// page's corners cut out of a little extra width at both ends.
    pub(super) fn shape_peek(&self, w: f64, h: f64) {
        use objc2_core_graphics::CGMutablePath;
        use objc2_quartz_core::CATransaction;
        let r = PAGE_RADIUS;
        // How far a curve's handles reach to draw a quarter circle.
        let k = r * 0.5523;
        // The edge from the page's top line round to its bottom one, `o` in.
        let edge = |path: &CGMutablePath, o: f64| unsafe {
            CGMutablePath::add_curve_to_point(Some(path), std::ptr::null(), w + r - k, o, w + o, r - k, w + o, r);
            CGMutablePath::add_line_to_point(Some(path), std::ptr::null(), w + o, h - r);
            CGMutablePath::add_curve_to_point(Some(path), std::ptr::null(), w + o, h - r + k, w + r - k, h - o, w + r, h - o);
        };
        let shape = CGMutablePath::new();
        let line = CGMutablePath::new();
        unsafe {
            CGMutablePath::move_to_point(Some(&shape), std::ptr::null(), 0.0, 0.0);
            CGMutablePath::add_line_to_point(Some(&shape), std::ptr::null(), w + r, 0.0);
            edge(&shape, 0.0);
            CGMutablePath::add_line_to_point(Some(&shape), std::ptr::null(), 0.0, h);
            CGMutablePath::close_subpath(Some(&shape));
            CGMutablePath::move_to_point(Some(&line), std::ptr::null(), w + r, 0.5);
        }
        edge(&line, 0.5);
        self.w.peek_shape.setFrame(rect(0.0, 0.0, w + r, h));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.w.peek_mask.setPath(Some(&shape));
        self.w.peek_line.setPath(Some(&line));
        CATransaction::commit();
    }

    pub(super) fn layout(&mut self) {
        self.fades_done();
        let size = self.w.root.bounds().size;
        let (w, h) = (size.width, size.height);
        // The top bar stays in full screen too: the spaces are in it.
        let top = self.w.title_h;
        // A private window says so at the left of the top bar.
        self.w.title.setHidden(!self.w.private);
        if self.w.private {
            set_text(&self.w.title, "Private");
            self.w.title.setTextColor(Some(&rgb(0xCC99CC, 1.0)));
            self.w.title.setAlignment(NSTextAlignment::Left);
            place(&self.w.title, 92.0, top / 2.0, 80.0);
        }
        self.w.spacebar.setFrame(rect(84.0, 0.0, w - 84.0, top));
        self.layout_spaces();
        let vertical = self.config.vertical_tabs;
        // The sidebar is either docked (the page makes room) or, when
        // hidden, floats over the page while the mouse is at the left edge.
        let panel_w = (self.config.sidebar_width as f64).clamp(160.0, 520.0).min(w * 0.6);
        let docked = vertical && self.config.sidebar_visible;
        let floating = vertical && !docked && self.w.peeking;
        let side_w = if docked { panel_w } else { 0.0 };
        let turns = self.change_sides(if docked || floating { panel_w } else { 0.0 });
        still(|| self.w.tabbar.setHidden(vertical));
        self.w.tabbar.setFrame(rect(0.0, top, w, PILL_H));
        let content_y = if vertical { top } else { top + TAB_H };
        let content_h = h - content_y - STATUS_H;
        // The page sits inside the window as a card. The bars and a docked
        // sidebar bring some of the margin with them; the status bar all of it.
        let page_x = if docked { side_w } else { PAGE_GAP };
        self.layout_pages(rect(page_x, content_y, w - page_x - PAGE_GAP, content_h));
        self.layout_sidebar(docked, floating, rect(0.0, content_y, panel_w, content_h));
        // (macOS would fade them in.)
        still(|| self.house_pills(vertical));
        self.w.status.setFrame(rect(0.0, h - STATUS_H, w, STATUS_H));

        if turns {
            self.settle_tabs(w, panel_w, content_h);
        } else {
            self.layout_tabs(w, panel_w, content_h);
        }
        self.layout_status(w);
        self.sync_ext();
        if self.w.palette.open {
            self.layout_palette();
        }
        self.refresh();
        self.ink_layout();
        self.layout_drawer();
        // Keep an open Settings window in step with changes made elsewhere.
        if let Some(ui) = self.settings.as_ref().filter(|ui| ui.window.isVisible()) {
            ui.sync(&self.config);
        }
    }

    /// The sidebar where it belongs: `docked`, `floating` over the page, or
    /// out of sight.
    fn layout_sidebar(&mut self, docked: bool, floating: bool, place: NSRect) {
        let (content_y, panel_w, content_h) = (place.origin.y, place.size.width, place.size.height);
        // The sidebar slides in from the left edge and back out. Sliding
        // out, it stays on screen until the motion ends, then a follow-up
        // layout hides it.
        let shown = docked || floating;
        if self.in_motion && !shown && self.w.side_shown {
            self.w.side_leaves = Some(Instant::now() + Duration::from_secs_f64(MOTION));
            let id = self.w.id;
            let when = dispatch2::DispatchTime::NOW.time((MOTION * 1.1e9) as i64);
            let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch_to(Some(id), Event::Layout));
        }
        let leaving = !shown && self.w.side_leaves.is_some_and(|t| Instant::now() < t);
        self.w.side_shown = shown;
        let peek = floating || leaving && !self.w.side_peek.isHidden();
        for (view, visible) in [(&*self.w.sidebar as &NSView, shown || leaving && self.config.vertical_tabs), (&*self.w.side_peek, peek)] {
            // It stays where it is and only its picture moves: outside the
            // window macOS stops drawing the names in it.
            let (at, fresh) = (rect(0.0, content_y, panel_w, content_h), view.isHidden());
            if fresh || !visible {
                jump(view, at);
            } else {
                self.slide(view, at);
            }
            // (macOS would fade it in, and the page be seen through it.)
            still(|| view.setHidden(!visible));
            self.slide_aside(view, panel_w, fresh, visible.then_some(shown));
        }
        self.shape_peek(panel_w, content_h);
        self.w.side_resize.setHidden(!docked && !floating);
        self.w.side_resize.setFrame(rect(panel_w - 3.0, content_y, 7.0, content_h));
        self.w.side_edge.setHidden(!self.config.vertical_tabs || docked || floating);
        self.w.side_edge.setFrame(rect(0.0, content_y, 5.0, content_h));
    }

    /// Tabs and folders sit in the sidebar or in the top bar.
    fn house_pills(&mut self, vertical: bool) {
        if self.w.pills_vertical != Some(vertical) {
            self.w.pills_vertical = Some(vertical);
            let parent: &NSView = if vertical { &self.w.strip } else { &self.w.tabbar };
            for tab in &self.w.tabs {
                parent.addSubview(&tab.view.pill);
            }
            for fv in &self.w.folder_views {
                parent.addSubview(&fv.row);
            }
            parent.addSubview(&self.w.folder_rule);
            parent.addSubview(&self.w.folder_add);
            if let Some((_, field)) = &self.w.naming {
                parent.addSubview(field);
            }
        }
    }

    /// The tabs on show, in order, with all others and the folders of other
    /// spaces hidden.
    fn shown_tabs(&self) -> Vec<usize> {
        let order = self.display_order(false);
        // (Hiding all and showing some again would redraw them.)
        for (i, tab) in self.w.tabs.iter().enumerate() {
            if !order.contains(&i) {
                tab.view.pill.setHidden(true);
            }
        }
        for (f, fv) in self.w.folders.iter().zip(&self.w.folder_views) {
            fv.row.setHidden(f.space != self.w.space);
        }
        order
    }

    /// A tab's row in the sidebar. The two of a split share one, placed with
    /// the left one. Returns how much further down the next one goes.
    fn side_row(&self, t: usize, x: f64, y: f64, w: f64, hint: &str) -> f64 {
        let step = SIDE_ROW_H + 2.0;
        match (self.half(t), self.mate(t)) {
            (Some(Half::Right), _) => return 0.0,
            (Some(Half::Left), Some(right)) => {
                // The active one has more of it.
                let share = if t == self.w.active { WIDE } else if right == self.w.active { 1.0 - WIDE } else { 0.5 };
                let left = ((w - 2.0) * share).round();
                place_pill(&self.w.tabs[t].view, x, y, left, SIDE_ROW_H, "");
                place_pill(&self.w.tabs[right].view, x + left + 2.0, y, w - left - 2.0, SIDE_ROW_H, "");
            }
            _ => place_pill(&self.w.tabs[t].view, x, y, w, SIDE_ROW_H, hint),
        }
        step
    }

    /// A tab in the top bar. The two of a split are next to each other, closer
    /// than others. Returns how much further on the next one goes.
    fn top_pill(&self, t: usize, x: f64, w: f64, hint: &str) -> f64 {
        let mut step = w + 4.0;
        match (self.half(t), self.mate(t)) {
            (Some(Half::Right), _) => return 0.0,
            (Some(Half::Left), Some(right)) => {
                place_pill(&self.w.tabs[t].view, x, 0.0, w, PILL_H, "");
                place_pill(&self.w.tabs[right].view, x + w + 2.0, 0.0, w, PILL_H, "");
                step += w + 2.0;
            }
            _ => place_pill(&self.w.tabs[t].view, x, 0.0, w, PILL_H, hint),
        }
        step
    }

    /// New Folder, the folders, a divider, New Tab and the loose tabs, from
    /// top to bottom. Returns where a row would start sideways.
    pub(super) fn layout_side_tabs(&mut self, panel_w: f64, content_h: f64) -> f64 {
        let shown = self.shown_tabs();
        let pill_w = (panel_w - 16.0).max(40.0);
        let mut row_y = 8.0;
        self.w.folder_add.setFrame(rect(8.0, row_y, pill_w, 28.0));
        self.w.folder_add_icon.setFrame(rect(8.0, 6.0, 16.0, 16.0));
        self.w.folder_add_text.setHidden(false);
        place(&self.w.folder_add_text, 30.0, 14.0, pill_w - 40.0);
        row_y += 30.0;
        for (fi, f) in self.w.folders.iter().enumerate() {
            if f.space != self.w.space {
                continue;
            }
            if let Some(fv) = self.w.folder_views.get(fi) {
                fv.row.setFrame(rect(8.0, row_y, pill_w, 28.0));
                fv.row.set_on(f.open);
                set_image(&fv.chevron, symbol_image(if f.open { "chevron.down" } else { "chevron.right" }, 8.5).as_deref());
                fv.icon.setFrame(rect(8.0, 6.0, 16.0, 16.0));
                fv.chevron.setFrame(rect(pill_w - 25.0, 6.0, 16.0, 16.0));
                place(&fv.name, 30.0, 14.0, pill_w - 60.0);
            }
            self.w.rows.push((row_y, 30.0, RowTarget::Folder(f.id)));
            row_y += 30.0;
            if f.open {
                for &t in shown.iter().filter(|&&t| self.w.tabs[t].folder == Some(f.id)) {
                    let step = self.side_row(t, 22.0, row_y, pill_w - 14.0, &hint(&shown, t));
                    if step > 0.0 {
                        self.w.rows.push((row_y, step, RowTarget::Tab(self.w.tabs[t].id)));
                    }
                    row_y += step;
                }
            }
        }
        self.w.folder_rule.setHidden(false);
        self.w.folder_rule.setFrame(rect(16.0, row_y + 5.0, pill_w - 16.0, 1.0));
        row_y += 12.0;
        self.w.side_new.setFrame(rect(8.0, row_y, pill_w, SIDE_ROW_H));
        self.w.side_new_icon.setFrame(rect(8.0, (SIDE_ROW_H - 16.0) / 2.0, 16.0, 16.0));
        place(&self.w.side_new_text, 30.0, SIDE_ROW_H / 2.0, pill_w - 40.0);
        row_y += SIDE_ROW_H + 2.0;
        for &t in shown.iter().filter(|&&t| self.w.tabs[t].folder.is_none()) {
            let step = self.side_row(t, 8.0, row_y, pill_w, &hint(&shown, t));
            if step > 0.0 {
                self.w.rows.push((row_y, step, RowTarget::Tab(self.w.tabs[t].id)));
            }
            row_y += step;
        }
        // macOS flashes the scroller as the sidebar appears, even with
        // nothing to scroll.
        self.w.sidebar.setHasVerticalScroller(row_y + 8.0 > content_h);
        self.w.strip.setFrame(rect(0.0, 0.0, panel_w, (row_y + 8.0).max(content_h)));
        8.0
    }

    /// [new folder][folder chip][its tabs]… | loose tabs, from left to
    /// right. Returns where they end.
    pub(super) fn layout_top_tabs(&mut self, w: f64) -> f64 {
        let shown = self.shown_tabs();
        let n = shown.len().max(1) as f64;
        // Folder chips take their room before the tabs.
        let chip_w = |fv: &FolderView| (28.0 + fv.name.fittingSize().width.ceil() + 24.0).min(176.0);
        let chips: f64 = self.w.folders.iter().zip(&self.w.folder_views).filter(|(f, _)| f.space == self.w.space).map(|(_, fv)| chip_w(fv) + 4.0).sum();
        // (The new-folder button and the divider are always there.)
        let avail = w - 16.0 - 32.0 - chips - 30.0 - 9.0;
        let pill_w = ((avail - (n - 1.0) * 4.0) / n).clamp(36.0, TAB_MAX_W).floor();
        let (mut x, y) = (8.0, 0.0);
        self.w.folder_add.setFrame(rect(x, y, 26.0, PILL_H));
        self.w.folder_add_icon.setFrame(rect(0.0, 0.0, 26.0, PILL_H));
        self.w.folder_add_text.setHidden(true);
        x += 30.0;
        for (fi, f) in self.w.folders.iter().enumerate() {
            if f.space != self.w.space {
                continue;
            }
            if let Some(fv) = self.w.folder_views.get(fi) {
                let fw = chip_w(fv);
                fv.row.setFrame(rect(x, y, fw, PILL_H));
                fv.row.set_on(f.open);
                set_image(&fv.chevron, symbol_image(if f.open { "chevron.down" } else { "chevron.right" }, 8.5).as_deref());
                fv.icon.setFrame(rect(7.0, (PILL_H - 16.0) / 2.0, 16.0, 16.0));
                fv.chevron.setFrame(rect(fw - 21.0, (PILL_H - 16.0) / 2.0, 16.0, 16.0));
                place(&fv.name, 28.0, PILL_H / 2.0, fw - 50.0);
                self.w.rows.push((x, fw + 4.0, RowTarget::Folder(f.id)));
                x += fw + 4.0;
            }
            if f.open {
                for &t in shown.iter().filter(|&&t| self.w.tabs[t].folder == Some(f.id)) {
                    let step = self.top_pill(t, x, pill_w, &hint(&shown, t));
                    if step > 0.0 {
                        self.w.rows.push((x, step, RowTarget::Tab(self.w.tabs[t].id)));
                    }
                    x += step;
                }
            }
        }
        self.w.folder_rule.setHidden(false);
        self.w.folder_rule.setFrame(rect(x + 2.0, y + 6.0, 1.0, PILL_H - 12.0));
        x += 9.0;
        for &t in shown.iter().filter(|&&t| self.w.tabs[t].folder.is_none()) {
            let step = self.top_pill(t, x, pill_w, &hint(&shown, t));
            if step > 0.0 {
                self.w.rows.push((x, step, RowTarget::Tab(self.w.tabs[t].id)));
            }
            x += step;
        }
        x
    }

    fn layout_status(&self, w: f64) {
        let by = ((STATUS_H - 22.0) / 2.0).floor();
        let cy = by + 11.0;
        let mut bx = 8.0;
        for b in [&self.w.back, &self.w.forward, &self.w.reload] {
            b.0.setFrame(rect(bx, by, 26.0, 22.0));
            b.1.setFrame(rect(0.0, 0.0, 26.0, 22.0));
            bx += 28.0;
        }
        let mut right = 8.0 + 34.0;
        self.w.hint.setFrame(rect(w - right, by, 34.0, 22.0));
        for b in self.w.ext_buttons.iter().rev() {
            right += 28.0;
            b.0.setFrame(rect(w - right, by, 26.0, 22.0));
            b.1.setFrame(rect(5.0, 3.0, 16.0, 16.0));
        }
        // Extensions and downloads are always in the bar; each says so
        // when it has nothing to show.
        right += 28.0;
        self.w.ext_all.0.setFrame(rect(w - right, by, 26.0, 22.0));
        self.w.ext_all.1.setFrame(rect(0.0, 0.0, 26.0, 22.0));
        right += 28.0;
        self.w.dl.button.setFrame(rect(w - right, by, 26.0, 22.0));
        self.w.dl.button_icon.setFrame(rect(0.0, 0.0, 26.0, 22.0));
        place(&self.w.hint_text, 0.0, 11.0, 34.0);
        let info_w = self.info_width(w - bx - right);
        place(&self.w.info, w - right - 10.0 - info_w, cy, info_w);
        let addr_w = w - bx - right - info_w - 28.0;
        self.w.address.setFrame(rect(bx + 4.0, by, addr_w, 22.0));
        place(&self.w.address_text, 8.0, 11.0, addr_w - 16.0);
    }

    /// How much of the status line its right part has: more when it has more
    /// to say, but some is always left for the address.
    fn info_width(&self, room: f64) -> f64 {
        let usual = 230.0_f64.min(room * 0.4);
        self.w.info.fittingSize().width.ceil().min(room * 0.7).max(usual)
    }

    /// Paint the tabs that do not look as they should. Pages report progress
    /// all the time and most of it changes nothing here.
    pub(super) fn paint_tabs(&self) {
        let lively = self.motion() && (self.test || NSApplication::sharedApplication(self.mtm).isActive());
        for (i, tab) in self.w.tabs.iter().enumerate().filter(|(_, t)| !t.view.pill.isHidden()) {
            let v = &tab.view;
            let active = i == self.w.active;
            let hover = self.w.hover_tab == Some(tab.id);
            let icon = self.icons.get(&tab.icon_url);
            let half = self.half(i);
            let look = TabLook {
                title: if half.is_some() && !tab.title.is_empty() {
                    // Two in one row: there is no room for the site's name too.
                    omnibox::without_site(&tab.title, &tab.url).into()
                } else if !tab.title.is_empty() {
                    tab.title.clone()
                } else if !tab.url.is_empty() {
                    omnibox::display_url(&tab.url)
                } else {
                    "New Tab".into()
                },
                active,
                hover,
                compact: v.title.isHidden(),
                half,
                sound: tab.sound(),
                lively: tab.sound() == Sound::On && lively,
                icon: icon.map_or(0, |i| Retained::as_ptr(i) as usize),
                tone: self.w.ink.tone,
                hue: self.w.ink.hue,
            };
            // On a tab that is only an icon, the × takes its place, once that
            // tab is the active one: a click meant to go there must not close it.
            let closes = hover && (active || !look.compact);
            // (Then there is nothing for the ring to be around.)
            let load = (tab.loading && tab.progress < 1.0 && !(closes && look.compact)).then(|| tab.progress.max(0.08));
            let color = self.w.spaces.get(self.w.space).map_or(ACCENT, |s| s.color);
            if v.marks.set_load(load, &rgb(color, 1.0), self.motion()) {
                // (At once: macOS draws it at its new size right away, and it
                // would only drift there from beside the ring's middle.)
                motion::still(|| v.icon.setFrame(icon_place(v)));
            }
            if v.look.borrow().as_ref() == Some(&look) {
                continue;
            }
            v.pill.set_on(active);
            // The two of a split look like one row in two parts.
            set_bg(&v.pill, &*if look.half.is_some() && !active { self.wash(if hover { 0.09 } else { 0.05 }) } else { self.tab_fill(active, hover) });
            set_ends(&v.pill, look.half != Some(Half::Right), look.half != Some(Half::Left));
            set_text(&v.title, &look.title);
            v.title.setTextColor(Some(&self.tab_tone(active, if active { TEXT } else { MUTED })));
            v.hint.setTextColor(Some(&self.tab_tone(active, FAINT)));
            v.close_icon.setContentTintColor(Some(&self.tab_tone(active, MUTED)));
            // The ⌘N hint and the × share one slot.
            v.close.setHidden(!closes);
            // What is heard shows as bars that move, before those two. A tab
            // with no room for that has it in place of its icon, where a click
            // still goes to the tab. One that is muted has a speaker there.
            let heard = look.sound == Sound::On;
            v.icon.setHidden(look.compact && (closes || heard));
            v.hint.setHidden(hover || look.compact || look.half.is_some());
            let speaker = (look.sound == Sound::Muted).then_some("speaker.slash.fill");
            v.sound.set_on(look.sound == Sound::Muted);
            v.sound.setHidden(look.sound == Sound::None || look.compact);
            let size = v.pill.frame().size;
            place(&v.title, 30.0, size.height / 2.0, title_w(size.width, look.sound != Sound::None, look.half.is_some()));
            v.sound_icon.setHidden(heard);
            let home: (&NSView, NSPoint) = if look.compact { (&v.pill, NSPoint::new(size.width / 2.0, size.height / 2.0)) } else { (&v.sound, NSPoint::new(10.0, 9.0)) };
            v.marks.set_bars((heard && !(closes && look.compact)).then_some(home), &self.tab_tone(active, MUTED), lively);
            if let Some(name) = speaker {
                set_image(&v.sound_icon, symbol_image(name, 9.0).as_deref());
                v.sound_icon.setContentTintColor(Some(&self.tab_tone(active, MUTED)));
            }
            let badge = speaker.filter(|_| look.compact).and_then(|name| symbol_image(name, 11.0));
            set_image(&v.icon, badge.as_ref().or(icon).or(self.globe.as_ref()).map(|i| &**i));
            v.icon.setContentTintColor((badge.is_some() || icon.is_none()).then(|| self.tab_tone(active, if badge.is_some() { MUTED } else { FAINT })).as_deref());
            *v.look.borrow_mut() = Some(look);
        }
    }

    pub(super) fn refresh(&mut self) {
        self.sync_clear();
        self.mark_page();
        self.paint_tabs();
        self.refresh_status();
    }

    /// The tab's address, after a warning when others on the network could
    /// read or change what it shows.
    fn show_address(&self, tab: &Tab) {
        let (label, muted) = (&self.w.address_text, self.tone(MUTED));
        let shown = Some(omnibox::display_url(&tab.url)).filter(|u| !u.is_empty()).unwrap_or_else(|| tab.no_address().into());
        if !tab.warns() {
            label.setTextColor(Some(&muted));
            return set_text(label, &shown);
        }
        // Amber on Dim's own dark chrome. On ink nothing but its own text
        // color is sure to be readable: there it is the stronger one.
        let warning = if self.w.ink.tone.is_some() { self.tone(TEXT) } else { rgb(WARN, 1.0) };
        let text = NSMutableAttributedString::new();
        for (part, color) in [("Not secure", &warning), ("  ·  ", &muted), (&shown, &muted)] {
            let face = font(11.5, true, false);
            // An attributed text does not follow the label's own way to cut.
            let cut = NSMutableParagraphStyle::new();
            cut.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            let attrs: Retained<NSDictionary<NSAttributedStringKey, AnyObject>> = NSDictionary::from_slices(
                &[unsafe { NSForegroundColorAttributeName }, unsafe { NSFontAttributeName }, unsafe { NSParagraphStyleAttributeName }],
                &[&**color as &AnyObject, &*face as &AnyObject, &*cut as &AnyObject],
            );
            let part = unsafe { NSAttributedString::new_with_attributes(&ns(part), &attrs) };
            text.appendAttributedString(&part);
        }
        label.setAttributedStringValue(&text);
    }

    pub(super) fn refresh_status(&mut self) {
        let Some(tab) = self.w.tabs.get(self.w.active) else { return };
        self.show_address(tab);
        let (can_back, can_fwd) = (tab.can_go_back(), tab.web.as_ref().is_some_and(|web| unsafe { web.canGoForward() }));
        self.w.back.1.setContentTintColor(Some(&*if can_back { self.tone(MUTED) } else { self.tone(FAINT).colorWithAlphaComponent(0.4) }));
        self.w.forward.1.setContentTintColor(Some(&*if can_fwd { self.tone(MUTED) } else { self.tone(FAINT).colorWithAlphaComponent(0.4) }));
        set_image(&self.w.reload.1, symbol_image(if tab.loading { "xmark" } else { "arrow.clockwise" }, 10.5).as_deref());

        let mut parts: Vec<String> = Vec::new();
        // Running downloads: the first by name, the rest as a count.
        let running = self.running();
        let downloading = running.last().and_then(|key| self.downloading.get(key)).map(|d| {
            let more = running.len() - 1;
            format!("↓ {} {}{}", palette::truncate(&d.name, 24), d.progress(), if more > 0 { format!(" +{more}") } else { String::new() })
        });
        if !self.w.notice.is_empty() {
            parts.extend(downloading);
            parts.push(self.w.notice.clone());
        } else {
            if let Some(v) = &self.update {
                parts.push(format!("↑ {v}"));
            }
            parts.extend(downloading);
            if (tab.zoom - 1.0).abs() > 0.01 {
                parts.push(format!("{:.0}%", tab.zoom * 100.0));
            }
            if tab.nav.blocked > 0 {
                parts.push(if tab.nav.blocked == 1 { "pop-up blocked".into() } else { format!("{} pop-ups blocked", tab.nav.blocked) });
            }
            if tab.blocked > 0 {
                parts.push(format!("{} blocked", tab.blocked));
            }
            if tab.loading {
                parts.push("loading".into());
            } else if let Some(ms) = tab.load_ms {
                parts.push(if ms >= 1000 { format!("{:.2} s", ms as f64 / 1000.0) } else { format!("{ms} ms") });
            }
            let n = self.w.tabs.iter().filter(|t| t.space == self.w.space).count();
            parts.push(format!("{n} tab{}", if n == 1 { "" } else { "s" }));
        }
        set_text(&self.w.info, &parts.join("  ·  "));
        let (room, had) = (self.w.address.frame().size.width + self.w.info.frame().size.width + 28.0, self.w.info.frame().size.width);
        if (self.info_width(room) - had).abs() > 1.0 {
            still(|| self.layout_status(self.w.root.bounds().size.width));
        }

        // How far the page is, along its top between its corners: only while
        // the ring in its tab is out of sight, as with the sidebar hidden.
        let pill = &tab.view.pill;
        let ring = !pill.isHiddenOrHasHiddenAncestor() && pill.visibleRect().size.height >= 1.0;
        let show = !ring && tab.loading && tab.progress < 1.0 && !matches!(self.w.drawer.open(), Some(Panel::Space(_)));
        self.w.progress.setHidden(!show);
        if show {
            let f = self.active_card().frame();
            self.w.progress.setFrame(rect(f.origin.x + PAGE_RADIUS, f.origin.y, ((f.size.width - 2.0 * PAGE_RADIUS) * tab.progress.max(0.08)).round(), 2.0));
        }
    }
}
