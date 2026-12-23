//! The command palette and find in page.

use super::*;

pub(super) const PALETTE_W: f64 = 640.0;
pub(super) const INPUT_H: f64 = 46.0;
pub(super) const ROW_H: f64 = 32.0;
pub(super) const ROWS: usize = 9;

pub(super) struct RowView {
    pub(super) row: Retained<DimView>,
    pub(super) icon: Retained<NSTextField>,
    pub(super) title: Retained<NSTextField>,
    pub(super) detail: Retained<NSTextField>,
}

pub(super) struct PaletteUi {
    pub(super) scrim: Retained<DimView>,
    pub(super) panel: Retained<NSView>,
    pub(super) fx: Retained<NSVisualEffectView>,
    pub(super) glass: Retained<NSImageView>,
    pub(super) input: Retained<NSTextField>,
    pub(super) rule: Retained<NSView>,
    pub(super) rows: Vec<RowView>,
    pub(super) open: bool,
    pub(super) mode: PaletteMode,
    pub(super) items: Vec<Item>,
    pub(super) selected: usize,
    pub(super) found: Option<bool>,
    /// Find in page: "2 of 5" beside the input.
    pub(super) count: Retained<NSTextField>,
    pub(super) find_total: usize,
    pub(super) find_index: usize,
    /// Where the pointer was when the rows were last laid out. A row only
    /// takes the selection once the pointer has moved from there, so a
    /// mouse left resting under the palette cannot change what Enter runs.
    pub(super) pointer: NSPoint,
}

pub(super) fn build_palette(mtm: MainThreadMarker, root: &DimView, handler: &Handler) -> PaletteUi {
    let scrim = DimView::new(mtm, Role::Scrim, 0);
    scrim.setHidden(true);
    root.addSubview(&scrim);

    // The shadow lives on an outer view so the rounded clip does not cut it.
    let panel = NSView::new(mtm);
    panel.setWantsLayer(true);
    let shadow = NSShadow::new();
    shadow.setShadowColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.55)));
    shadow.setShadowBlurRadius(40.0);
    shadow.setShadowOffset(NSSize::new(0.0, -14.0));
    panel.setShadow(Some(&shadow));
    scrim.addSubview(&panel);

    let fx = NSVisualEffectView::new(mtm);
    fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
    fx.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
    fx.setState(NSVisualEffectState::Active);
    fx.setWantsLayer(true);
    if let Some(layer) = fx.layer() {
        layer.setCornerRadius(14.0);
        layer.setCornerCurve(unsafe { objc2_quartz_core::kCACornerCurveContinuous });
        layer.setMasksToBounds(true);
        layer.setBorderColor(Some(&white(0.14).CGColor()));
        layer.setBorderWidth(1.0);
    }
    panel.addSubview(&fx);
    // A dark base under the text: over a white page the glass alone is gray.
    let base = NSView::new(mtm);
    set_bg(&base, &rgb(0x16181E, 0.86));
    base.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    base.setFrame(fx.bounds());
    fx.addSubview(&base);

    let glass = symbol(mtm, "magnifyingglass", 14.0, &rgb(MUTED, 1.0));
    fx.addSubview(&glass);
    let input = NSTextField::new(mtm);
    input.setBordered(false);
    input.setBezeled(false);
    input.setDrawsBackground(false);
    input.setFocusRingType(NSFocusRingType::None);
    input.setFont(Some(&font(16.0, false, false)));
    input.setTextColor(Some(&rgb(TEXT, 1.0)));
    unsafe { input.setDelegate(Some(ProtocolObject::from_ref(handler))) };
    if let Some(cell) = input.cell() {
        cell.setScrollable(true);
        cell.setWraps(false);
    }
    fx.addSubview(&input);
    let count = label(mtm, "", &font(12.0, true, false), &rgb(MUTED, 1.0));
    count.setAlignment(NSTextAlignment::Right);
    fx.addSubview(&count);
    let rule = NSView::new(mtm);
    set_bg(&rule, &white(0.08));
    fx.addSubview(&rule);

    let mut rows = Vec::new();
    for i in 0..ROWS {
        let row = DimView::new(mtm, Role::Row, i as u32);
        set_radius(&row, 8.0);
        let icon = label(mtm, "", &font(13.0, false, false), &rgb(MUTED, 1.0));
        icon.setAlignment(NSTextAlignment::Center);
        let title = label(mtm, "", &font(13.5, false, false), &rgb(TEXT, 1.0));
        let detail = label(mtm, "", &font(11.5, true, false), &rgb(MUTED, 1.0));
        detail.setAlignment(NSTextAlignment::Right);
        row.addSubview(&icon);
        row.addSubview(&title);
        row.addSubview(&detail);
        fx.addSubview(&row);
        rows.push(RowView { row, icon, title, detail });
    }
    PaletteUi {
        scrim,
        panel,
        fx,
        glass,
        input,
        rule,
        rows,
        open: false,
        mode: PaletteMode::All,
        items: Vec::new(),
        selected: 0,
        found: None,
        count,
        find_total: 0,
        find_index: 0,
        pointer: NSPoint::new(-1.0, -1.0),
    }
}

impl App {
    pub(super) fn open_palette(&mut self, mode: PaletteMode) {
        self.close_drawer();
        self.w.palette.mode = mode;
        self.w.palette.open = true;
        self.w.palette.found = None;
        let text = match mode {
            PaletteMode::Navigate => self.w.tabs.get(self.w.active).map(|t| t.url.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        set_text(&self.w.palette.input, &text);
        let placeholder = match mode {
            PaletteMode::All => "Search tabs, commands, history — or type a URL",
            PaletteMode::Navigate => "Go to address or search",
            PaletteMode::NewTab => "Open in new tab",
            PaletteMode::Find => "Find in page",
            PaletteMode::Split => "Open beside this page",
        };
        let color = self.tone(MUTED);
        let face = font(16.0, false, false);
        let attrs: Retained<NSDictionary<NSAttributedStringKey, AnyObject>> = NSDictionary::from_slices(&[unsafe { NSForegroundColorAttributeName }, unsafe { NSFontAttributeName }], &[&*color as &AnyObject, &*face as &AnyObject]);
        let text = unsafe { NSAttributedString::new_with_attributes(&ns(placeholder), &attrs) };
        self.w.palette.input.setPlaceholderAttributedString(Some(&text));
        let closed = self.w.palette.scrim.isHidden();
        self.w.palette.scrim.set_on(true);
        self.w.palette.scrim.setHidden(false);
        self.w.window.makeFirstResponder(Some(&self.w.palette.input));
        if let Some(editor) = self.w.palette.input.currentEditor() {
            unsafe { editor.selectAll(None) };
        }
        self.palette_changed();
        // It can be typed in from the first moment; only the look settles.
        let panel = &self.w.palette.panel;
        if !self.motion() {
            panel.setAlphaValue(1.0);
        } else {
            if closed {
                still(|| panel.setAlphaValue(0.0));
            }
            Self::settle(panel, true, 0.04, || {});
        }
    }

    pub(super) fn close_palette(&mut self) {
        if !self.w.palette.open {
            return;
        }
        self.w.palette.open = false;
        self.w.palette.scrim.set_on(false);
        if self.motion() {
            let id = self.w.id;
            Self::settle(&self.w.palette.panel, false, 0.02, move || dispatch_to(Some(id), Event::PaletteGone));
        } else {
            self.palette_gone();
        }
        if let Some(web) = self.page() {
            self.w.window.makeFirstResponder(Some(web));
        }
    }

    /// It has faded away, unless it was opened again meanwhile.
    pub(super) fn palette_gone(&self) {
        if !self.w.palette.open {
            self.w.palette.scrim.setHidden(true);
        }
    }

    pub(super) fn palette_text(&self) -> String {
        self.w.palette.input.stringValue().to_string()
    }

    pub(super) fn palette_changed(&mut self) {
        if !self.w.palette.open {
            return;
        }
        let text = self.palette_text();
        if self.w.palette.mode == PaletteMode::Find {
            self.w.palette.items.clear();
            self.find(&text, true, true);
        } else {
            // Tabs from every window, this one's first.
            // Beside the page: this window's, and not what is on screen.
            let (split, shown) = (self.w.palette.mode == PaletteMode::Split, self.on_screen());
            let others = self.others.iter().filter(|_| !split).flat_map(|w| w.tabs.iter());
            let infos: Vec<TabInfo> = self.w.tabs.iter().enumerate().filter(|(i, t)| !split || !shown.contains(i) && !t.url.is_empty()).map(|(_, t)| t).chain(others).map(|t| TabInfo { id: t.id, title: &t.title, url: &t.url }).collect();
            let active: Vec<(String, usize)> = self.running().into_iter().map(|k| (k, &self.downloading[&k])).map(|(k, d)| (format!("{} ({})", d.name, d.progress()), k)).collect();
            let src = Sources { tabs: &infos, history: self.history.entries(), downloads: self.past_downloads().1, active_downloads: &active };
            self.w.palette.items = palette::build(self.w.palette.mode, &text, &src, ROWS, now());
        }
        self.w.palette.selected = 0;
        self.w.palette.pointer = NSEvent::mouseLocation();
        self.layout_palette();
        self.say_selected();
    }

    /// The keyboard stays in the field, so VoiceOver has to be told what
    /// Return would open.
    fn say_selected(&self) {
        if let Some(item) = self.w.palette.items.get(self.w.palette.selected) {
            say(&self.w.window, &format!("{} {}", item.title, item.detail));
        }
    }

    /// Show "2 of 5" (or "no matches") beside the find field.
    pub(super) fn show_find_count(&self) {
        let p = &self.w.palette;
        let text = if p.mode != PaletteMode::Find || self.palette_text().is_empty() {
            String::new()
        } else if p.find_total == 0 {
            "no matches".to_string()
        } else {
            format!("{} of {}", p.find_index, p.find_total)
        };
        set_text(&p.count, &text);
    }

    /// `fresh` is a new search term (count it); otherwise step to the
    /// next or previous match.
    pub(super) fn find(&mut self, text: &str, forward: bool, fresh: bool) {
        let Some(web) = self.page().cloned() else { return };
        if text.is_empty() {
            self.w.palette.find_total = 0;
            self.show_find_count();
            return;
        }
        if fresh {
            // WebKit's find does not report a count, so count the visible
            // text ourselves.
            self.w.palette.find_index = 0;
            let js = format!(
                "(()=>{{const t={}.toLowerCase();const s=(document.body?document.body.innerText:'').toLowerCase();let n=0,i=0;while(t&&(i=s.indexOf(t,i))>=0){{n++;i+=t.length}}return n}})()",
                json(text)
            );
            let term = text.to_string();
            let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                let n = unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSNumber>()).map(|n| n.as_usize()).unwrap_or(0);
                dispatch(Event::FindCount(term.clone(), n));
            });
            unsafe { web.evaluateJavaScript_completionHandler(&ns(&js), Some(&block)) };
        } else if self.w.palette.find_total > 0 {
            let n = self.w.palette.find_total;
            self.w.palette.find_index = if forward { self.w.palette.find_index % n + 1 } else { (self.w.palette.find_index + 2 * n - 2) % n + 1 };
            self.show_find_count();
        }
        let config = unsafe { WKFindConfiguration::new(self.mtm) };
        unsafe {
            config.setBackwards(!forward);
            config.setWraps(true);
            config.setCaseSensitive(false);
        }
        let block = RcBlock::new(move |_result: std::ptr::NonNull<WKFindResult>| {});
        unsafe { web.findString_withConfiguration_completionHandler(&ns(text), Some(&config), &block) };
    }

    pub(super) fn palette_key(&mut self, key: Key) {
        if !self.w.palette.open {
            return;
        }
        let n = self.w.palette.items.len();
        match key {
            Key::Escape => self.close_palette(),
            Key::Up if n > 0 => {
                self.w.palette.selected = (self.w.palette.selected + n - 1) % n;
                self.paint_rows();
                self.say_selected();
            }
            Key::Down if n > 0 => {
                self.w.palette.selected = (self.w.palette.selected + 1) % n;
                self.paint_rows();
                self.say_selected();
            }
            Key::Up | Key::Down => {}
            Key::Enter(shift) => {
                if self.w.palette.mode == PaletteMode::Find {
                    let text = self.palette_text();
                    self.find(&text, !shift, false);
                    return;
                }
                let Some(item) = self.w.palette.items.get(self.w.palette.selected).cloned() else { return };
                let mode = self.w.palette.mode;
                self.close_palette();
                match item.action {
                    palette::Action::Command(cmd) => self.run(cmd),
                    palette::Action::SwitchTab(id) if mode == PaletteMode::Split => {
                        if let Some(keep) = self.w.tabs.get(self.w.active).map(|t| t.id) {
                            self.join(keep, id, true);
                        }
                    }
                    palette::Action::Open(url) if mode == PaletteMode::Split => self.open_beside(&url),
                    palette::Action::SwitchTab(id) => {
                        // It may be in another window: go there.
                        if self.locate(|t| t.id == id) {
                            if let Some(i) = self.index_of(id) {
                                self.activate(i);
                            }
                            self.w.window.makeKeyAndOrderFront(None);
                            self.key = self.w.id;
                        }
                    }
                    palette::Action::Open(url) => {
                        if mode == PaletteMode::NewTab || self.w.tabs.is_empty() {
                            self.add_tab(Some(&url), None, false);
                            self.layout();
                        } else {
                            self.load(self.w.active, &url);
                            self.refresh();
                        }
                    }
                    palette::Action::CancelDownload(key) => self.cancel_download(key),
                    palette::Action::Reveal(path) => {
                        NSWorkspace::sharedWorkspace().selectFile_inFileViewerRootedAtPath(Some(&ns(&path)), ns_string!(""));
                    }
                }
            }
        }
    }

    pub(super) fn layout_palette(&mut self) {
        let size = self.w.root.bounds().size;
        let p = &self.w.palette;
        p.scrim.setFrame(rect(0.0, 0.0, size.width, size.height));
        let n = p.items.len().min(ROWS);
        let w = PALETTE_W.min(size.width - 40.0);
        let h = INPUT_H + if n > 0 { 1.0 + 6.0 + n as f64 * ROW_H + 6.0 } else { 0.0 };
        let top = self.w.title_h + TAB_H + 56.0;
        p.panel.setFrame(rect(((size.width - w) / 2.0).round(), top.min((size.height - h - 20.0).max(0.0)), w, h));
        // The effect view is not flipped: lay it out from its top edge.
        p.fx.setFrame(rect(0.0, 0.0, w, h));
        // The window's ink, as if the box were a hole in the page.
        let at = p.panel.frame().origin;
        self.w.ink.card.view.setFrame(rect(-at.x, at.y + h - size.height, size.width, size.height));
        let from_top = |y: f64, hh: f64| h - y - hh;
        p.glass.setFrame(rect(14.0, from_top(0.0, INPUT_H), 22.0, INPUT_H));
        let ih = p.input.fittingSize().height;
        let finding = p.mode == PaletteMode::Find;
        let count_w = if finding { 110.0 } else { 0.0 };
        p.input.setFrame(rect(44.0, from_top((INPUT_H - ih) / 2.0, ih).round(), w - 60.0 - count_w, ih));
        p.count.setHidden(!finding);
        let ch = p.count.fittingSize().height.max(14.0);
        p.count.setFrame(rect(w - count_w - 14.0, from_top((INPUT_H - ch) / 2.0, ch).round(), count_w, ch));
        p.rule.setFrame(rect(0.0, from_top(INPUT_H, 1.0), w, 1.0));
        p.rule.setHidden(n == 0);
        for (i, r) in p.rows.iter().enumerate() {
            let show = i < n;
            r.row.setHidden(!show);
            if !show {
                continue;
            }
            let item = &p.items[i];
            r.row.setFrame(rect(6.0, from_top(INPUT_H + 7.0 + i as f64 * ROW_H, ROW_H), w - 12.0, ROW_H));
            let rw = w - 12.0;
            set_text(&r.icon, item.icon());
            set_text(&r.title, &item.title);
            set_text(&r.detail, &item.detail);
            let detail_w = if item.detail.is_empty() { 0.0 } else { (rw * 0.42).min(r.detail.fittingSize().width + 4.0) };
            place(&r.icon, 8.0, ROW_H / 2.0, 22.0);
            place(&r.title, 38.0, ROW_H / 2.0, rw - 38.0 - detail_w - 20.0);
            place(&r.detail, rw - detail_w - 12.0, ROW_H / 2.0, detail_w);
        }
        self.paint_rows();
    }

    pub(super) fn paint_rows(&self) {
        for (i, r) in self.w.palette.rows.iter().enumerate() {
            let on = i == self.w.palette.selected;
            r.row.set_on(on);
            let inked = self.w.ink.tone.is_some();
            set_bg(&r.row, &*if inked { self.tab_fill(on, false) } else { white(if on { 0.10 } else { 0.0 }) });
            r.icon.setTextColor(Some(&*if on && !inked { rgb(ACCENT, 1.0) } else { self.tab_tone(on, MUTED) }));
            r.title.setTextColor(Some(&self.tab_tone(on, TEXT)));
            r.detail.setTextColor(Some(&self.tab_tone(on, MUTED)));
        }
    }

    /// Color the palette like the rest of the chrome.
    pub(super) fn tint_palette(&self) {
        let p = &self.w.palette;
        // Also what the caret and selected text are drawn for.
        let name = unsafe { if self.w.ink.tone == Some(true) { NSAppearanceNameAqua } else { NSAppearanceNameDarkAqua } };
        p.fx.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        p.glass.setContentTintColor(Some(&self.tone(MUTED)));
        p.input.setTextColor(Some(&self.tone(TEXT)));
        p.count.setTextColor(Some(&self.tone(MUTED)));
        set_bg(&p.rule, &self.wash(0.08));
        self.paint_rows();
    }
}
