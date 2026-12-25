//! What each command, click and hover does.

use super::*;

/// The next or previous tab. `all` are the tabs of a space in the order they
/// are shown and `shown` the ones on show, without those in closed folders.
/// Closed folders are skipped, unless there is nothing else to go to; from a
/// tab inside one, it goes on from that place.
fn step(all: &[usize], shown: &[usize], active: usize, forward: bool) -> Option<usize> {
    let list = if shown.is_empty() { all } else { shown };
    let from = all.iter().position(|&t| t == active).unwrap_or(0);
    let around = |k: usize| all[(from + if forward { k } else { all.len() - k }) % all.len()];
    (1..all.len()).map(around).find(|t| list.contains(t))
}

/// The tab to change places with to move the active one: its neighbour on
/// show, if they are in the same folder (or both in none).
pub(super) fn swap_with(shown: &[usize], active: usize, left: bool, folder: impl Fn(usize) -> Option<u32>) -> Option<usize> {
    let at = shown.iter().position(|&t| t == active)?;
    let other = *shown.get(if left { at.checked_sub(1)? } else { at + 1 })?;
    (folder(other) == folder(active)).then_some(other)
}

impl App {
    pub(super) fn click(&mut self, role: Role, arg: u32) {
        match role {
            Role::Tab => {
                // Only a tab of the space on show: a press that lands on a
                // tab just moved elsewhere must not pull its page back.
                if let Some(i) = self.index_of(arg).filter(|&i| self.w.tabs[i].space == self.w.space) {
                    self.w.pressed_from = self.w.tabs.get(self.w.active).map(|t| t.id);
                    if crate::views::TAB_PRESS.get().is_some() {
                        self.stay_awake();
                    }
                    self.activate(i);
                }
            }
            Role::TabClose => {
                if let Some(i) = self.index_of(arg) {
                    self.close_tab(i);
                }
            }
            Role::TabSound => {
                if let Some(i) = self.index_of(arg) {
                    self.toggle_mute(i);
                }
            }
            Role::NewTab => self.run(Command::Palette(PaletteMode::NewTab)),
            Role::Back => self.run(Command::Back),
            Role::Forward => self.run(Command::Forward),
            Role::Reload => {
                let loading = self.w.tabs.get(self.w.active).map(|t| t.loading).unwrap_or(false);
                self.run(if loading { Command::Stop } else { Command::Reload });
            }
            Role::Address => self.run(Command::Palette(PaletteMode::Navigate)),
            Role::PaletteHint => self.run(Command::Palette(PaletteMode::All)),
            Role::Scrim => self.close_palette(),
            Role::Space => {
                self.close_drawer();
                self.switch_space(arg as usize);
            }
            Role::SpaceColor | Role::SpaceInk | Role::SpacePages | Role::SpaceDo => self.space_part(role, arg),
            Role::SpaceAdd => self.new_space(""),
            Role::SpaceBar | Role::SideResize | Role::SplitResize | Role::SpaceOpacity => {}
            Role::Downloads => self.toggle_downloads(),
            Role::Extensions => self.toggle_ext_panel(),
            Role::ExtSwitch => self.ext_menu_action(((arg as isize) << 8) | 1),
            Role::ExtRemove => {
                let Some(item) = self.ext_items.get(arg as usize) else { return };
                let name = self.ext_name(&item.path);
                if self.confirm(&format!("Remove “{name}”?"), "You can add it again later.", "Remove") {
                    self.ext_menu_action(((arg as isize) << 8) | 2);
                }
            }
            Role::ExtAdd => {
                self.close_drawer();
                self.ext_menu_action(arg as isize);
            }
            Role::ExtRow => {
                // The same as its button in the bar.
                let running = self.ext_items.get(arg as usize).and_then(|item| self.ext_paths.iter().position(|p| *p == item.path));
                if let Some(i) = running {
                    self.close_drawer();
                    self.click(Role::ExtAction, i as u32);
                }
            }
            Role::DownloadAction => self.download_action(arg as usize),
            Role::DownloadsClear => self.clear_downloads(),
            Role::Folder => {
                if let Some(f) = self.w.folders.iter_mut().find(|f| f.id == arg) {
                    f.open = !f.open;
                    self.layout();
                    self.save_session();
                }
            }
            Role::FolderAdd => {
                let id = self.new_folder("");
                self.start_naming(Named::Folder(id));
            }
            Role::ExtAction => {
                if let Some((_, ctx)) = self.extensions.get(arg as usize) {
                    let tab = self.w.tabs.get(self.w.active).map(|t| ExtTab::proto(&t.ext));
                    unsafe { ctx.performActionForTab(tab.as_deref()) };
                }
            }
            Role::Row => {
                self.w.palette.selected = arg as usize;
                self.palette_key(Key::Enter(false));
            }
            Role::None | Role::SideEdge | Role::SidePeek => {}
        }
    }

    pub(super) fn hover(&mut self, role: Role, arg: u32, inside: bool) {
        match role {
            Role::Tab => {
                self.w.hover_tab = if inside { Some(arg) } else if self.w.hover_tab == Some(arg) { None } else { self.w.hover_tab };
                self.paint_tabs();
            }
            Role::TabSound => {
                if let Some(i) = self.index_of(arg) {
                    let active = i == self.w.active;
                    let v = &self.w.tabs[i].view;
                    set_bg(&v.sound, &*if active && self.w.ink.tone.is_some() { rgb(0, if inside { 0.1 } else { 0.0 }) } else { self.wash(if inside { 0.16 } else { 0.0 }) });
                    v.sound_icon.setContentTintColor(Some(&self.tab_tone(active, if inside { TEXT } else { MUTED })));
                }
            }
            Role::TabClose => {
                if let Some(i) = self.index_of(arg) {
                    let active = i == self.w.active;
                    set_bg(&self.w.tabs[i].view.close, &*if active && self.w.ink.tone.is_some() { rgb(0, if inside { 0.1 } else { 0.0 }) } else { self.wash(if inside { 0.16 } else { 0.0 }) });
                    self.w.tabs[i].view.close_icon.setContentTintColor(Some(&self.tab_tone(active, if inside { TEXT } else { MUTED })));
                }
            }
            Role::NewTab => {
                set_bg(&self.w.plus, &self.wash(if inside { 0.08 } else { 0.0 }));
                set_bg(&self.w.side_new, &self.wash(if inside { 0.06 } else { 0.0 }));
            }
            Role::Back => set_bg(&self.w.back.0, &self.wash(if inside { 0.08 } else { 0.0 })),
            Role::Forward => set_bg(&self.w.forward.0, &self.wash(if inside { 0.08 } else { 0.0 })),
            Role::Reload => set_bg(&self.w.reload.0, &self.wash(if inside { 0.08 } else { 0.0 })),
            Role::SpaceBar => {}
            Role::Space => {
                if let Some(c) = self.w.space_chips.get(arg as usize) {
                    if self.w.drawer.is(Panel::Space(arg as usize)) {
                        return;
                    }
                    let on = arg as usize == self.w.space;
                    set_bg(&c.chip, &self.wash(match (on, inside) { (true, true) => 0.17, (true, false) => 0.12, (false, true) => 0.06, _ => 0.0 }));
                }
            }
            Role::SpaceColor | Role::SpaceInk | Role::SpacePages | Role::SpaceDo => self.hover_space_part(role, arg, inside),
            Role::Folder => {
                if let Some(fi) = self.w.folders.iter().position(|f| f.id == arg) {
                    set_bg(&self.w.folder_views[fi].row, &self.wash(if inside { 0.05 } else { 0.0 }));
                }
            }
            Role::FolderAdd => set_bg(&self.w.folder_add, &self.wash(if inside { 0.12 } else { 0.0 })),
            Role::Downloads if !self.w.drawer.is(Panel::Downloads) => set_bg(&self.w.dl.button, &self.wash(if inside { 0.10 } else { 0.0 })),
            Role::Extensions if !self.w.drawer.is(Panel::Extensions) => set_bg(&self.w.ext_all.0, &self.wash(if inside { 0.10 } else { 0.0 })),
            Role::ExtRow | Role::ExtRemove | Role::ExtAdd => {
                if let Some(v) = self.w.ext_panel.parts.borrow().iter().find(|v| v.role() == role && v.arg() == arg) {
                    set_bg(v, &self.wash(if !inside { 0.0 } else if role == Role::ExtRemove { 0.12 } else { 0.06 }));
                }
            }
            Role::DownloadsClear => set_bg(&self.w.dl.clear, &self.wash(if inside { 0.10 } else { 0.0 })),
            Role::DownloadAction => {
                if let Some(v) = self.w.dl.rows.get(arg as usize) {
                    set_bg(&v.button, &self.wash(if inside { 0.12 } else { 0.0 }));
                }
            }
            Role::SpaceAdd => set_bg(&self.w.space_add, &self.wash(if inside { 0.12 } else { 0.0 })),
            Role::SideEdge if inside => {
                self.w.peeking = true;
                self.animated(|a| a.layout());
            }
            Role::SidePeek if !inside && self.w.peeking && !self.w.resizing && self.w.naming.is_none() => {
                self.w.peeking = false;
                self.animated(|a| a.layout());
            }
            Role::ExtAction => {
                if let Some(b) = self.w.ext_buttons.get(arg as usize) {
                    set_bg(&b.0, &self.wash(if inside { 0.10 } else { 0.0 }));
                }
            }
            Role::Address => set_bg(&self.w.address, &self.wash(if inside { 0.05 } else { 0.0 })),
            Role::PaletteHint => set_bg(&self.w.hint, &self.wash(if inside { 0.12 } else { 0.06 })),
            Role::Row => {
                let moved = NSEvent::mouseLocation() != self.w.palette.pointer;
                if inside && moved && (arg as usize) < self.w.palette.items.len() && self.w.palette.selected != arg as usize {
                    self.w.palette.selected = arg as usize;
                    self.paint_rows();
                }
            }
            _ => {}
        }
    }

    pub(super) fn run(&mut self, cmd: Command) {
        let web = self.page().cloned();
        match cmd {
            Command::Palette(mode) => self.open_palette(mode),
            Command::CloseTab => self.close_tab(self.w.active),
            Command::ReopenClosedTab => self.reopen_closed(),
            Command::DuplicateTab => {
                if let Some(url) = self.w.tabs.get(self.w.active).map(|t| t.url.clone()).filter(|u| !u.is_empty()) {
                    self.add_tab(Some(&url), None, false);
                    self.layout();
                    self.save_session();
                }
            }
            // Tab commands act on the tabs of the current space.
            Command::NextTab | Command::PrevTab => {
                if let Some(t) = step(&self.display_order(true), &self.visible(), self.w.active, cmd == Command::NextTab) {
                    self.activate(t);
                }
            }
            Command::SelectTab(i) => {
                if let Some(&t) = self.visible().get(i) {
                    self.activate(t);
                }
            }
            Command::SelectLastTab => {
                if let Some(&t) = self.visible().last().or(self.display_order(true).last()) {
                    self.activate(t);
                }
            }
            Command::MoveTabLeft | Command::MoveTabRight => self.move_active(cmd == Command::MoveTabLeft),
            Command::SplitView => {
                if self.mate(self.w.active).is_some() {
                    self.unsplit(self.w.active);
                } else if self.can_split() {
                    self.open_palette(PaletteMode::Split);
                }
            }
            Command::CloseOtherTabs | Command::CloseTabsToRight => {
                let order = self.display_order(true);
                let from = match cmd {
                    Command::CloseOtherTabs => 0,
                    _ => order.iter().position(|&t| t == self.w.active).map_or(order.len(), |p| p + 1),
                };
                let ids: Vec<u32> = order[from..].iter().filter(|&&t| t != self.w.active && self.w.tabs[t].folder.is_none()).map(|&t| self.w.tabs[t].id).collect();
                for id in ids {
                    if let Some(i) = self.index_of(id) {
                        self.close_tab(i);
                    }
                }
            }
            Command::Reload | Command::HardReload => self.reload_tab(self.w.active, cmd == Command::HardReload),
            Command::Stop => {
                if let Some(web) = web {
                    unsafe { web.stopLoading() };
                }
            }
            Command::ToggleMute => self.toggle_mute(self.w.active),
            Command::Back => self.go_back(self.w.active),
            Command::Forward => self.go_forward(self.w.active),
            Command::OpenBlockedPopup => self.open_blocked_popup(),
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
                if let Some(tab) = self.w.tabs.get_mut(self.w.active) {
                    tab.zoom = match cmd {
                        Command::ZoomIn => (tab.zoom + 0.1).min(3.0),
                        Command::ZoomOut => (tab.zoom - 0.1).max(0.3),
                        _ => 1.0,
                    };
                    if let Some(web) = &tab.web {
                        unsafe { web.setPageZoom(tab.zoom) };
                    }
                    self.refresh_status();
                }
            }
            Command::DevTools => {
                // WebKit's Web Inspector. `_inspector` is not public API.
                if let Some(web) = web {
                    unsafe {
                        if web.respondsToSelector(sel!(_inspector)) {
                            let inspector: *mut AnyObject = msg_send![&*web, _inspector];
                            if let Some(inspector) = inspector.as_ref() {
                                let visible: bool = msg_send![inspector, isVisible];
                                if visible {
                                    let _: () = msg_send![inspector, close];
                                } else {
                                    let _: () = msg_send![inspector, show];
                                }
                            }
                        }
                    }
                }
            }
            Command::ClearHistory => {
                self.history.clear();
                self.forget_site_icons();
                self.forget_closed();
                self.set_notice("history cleared");
            }
            Command::CopyUrl | Command::CopyMarkdownLink => {
                if let Some(tab) = self.w.tabs.get(self.w.active) {
                    if tab.url.is_empty() {
                        return self.set_notice("no address here to copy");
                    }
                    let text = if cmd == Command::CopyUrl { tab.url.clone() } else { format!("[{}]({})", tab.title, tab.url) };
                    let pb = NSPasteboard::generalPasteboard();
                    pb.clearContents();
                    pb.setString_forType(&ns(&text), unsafe { NSPasteboardTypeString });
                    self.set_notice("copied");
                }
            }
            Command::ToggleVerticalTabs => {
                self.config.vertical_tabs = !self.config.vertical_tabs;
                self.config.sidebar_visible = true;
                self.config.save(&self.data_dir);
                self.each_win(|a| a.animated(|b| b.layout()));
            }
            Command::ToggleSidebar => {
                self.w.peeking = false;
                if self.config.vertical_tabs {
                    self.config.sidebar_visible = !self.config.sidebar_visible;
                } else {
                    self.config.vertical_tabs = true;
                    self.config.sidebar_visible = true;
                }
                self.config.save(&self.data_dir);
                self.each_win(|a| a.animated(|b| b.layout()));
            }
            Command::ShowDownloads => {
                let dir = download_target("x");
                if let Some(dir) = dir.parent() {
                    self.show_outside(dir, false);
                }
            }
            Command::OpenSettings => {
                if self.settings.is_none() {
                    self.settings = Some(SettingsUi::new(self.mtm, &self.handler));
                }
                if let Some(ui) = &self.settings {
                    ui.sync(&self.config);
                    ui.sync_permissions();
                    ui.sync_default();
                    ui.window.makeKeyAndOrderFront(None);
                }
                self.sync_settings_extensions();
            }
            Command::Print => {
                if let Some(web) = web {
                    unsafe {
                        let op = web.printOperationWithPrintInfo(&NSPrintInfo::sharedPrintInfo());
                        if let Some(view) = op.view() {
                            view.setFrame(web.bounds());
                        }
                        op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(&self.w.window, None, None, std::ptr::null_mut());
                    }
                }
            }
            Command::CheckForUpdates => match &self.updater {
                Some(updater) => updater.check(),
                None => self.set_notice("updates are available in the installed app"),
            },
            Command::Quit => request_quit(self.mtm),
            Command::NewWindow => self.new_window(false),
            Command::NewPrivateWindow => self.new_window(true),
            Command::NewSpace => self.new_space(""),
            Command::InkTheme => self.open_ink(),
            Command::NextSpace => self.picked(pick::NEXT_SPACE, 0, 0),
            Command::PrevSpace => self.picked(pick::PREV_SPACE, 0, 0),
            Command::NewFolder => self.picked(pick::NEW_FOLDER, 0, 0),
            Command::ShowWelcome => {
                let i = self.insert_tab(None);
                self.activate(i);
                self.show_welcome(i, false);
                self.layout();
            }
            Command::ShowHistory => {
                let i = self.insert_tab(None);
                self.activate(i);
                self.show_history(i);
                self.layout();
            }
            Command::SleepOtherTabs => {
                let (space, shown) = (self.w.space, self.on_screen());
                let mut slept = 0;
                for i in 0..self.w.tabs.len() {
                    let t = &self.w.tabs[i];
                    if !shown.contains(&i) && t.space == space && t.pending.is_none() && !t.url.is_empty() && t.internal.is_none() {
                        if !self.ask_first(Leaving::Sleep(self.w.tabs[i].id)) {
                            self.unload(i);
                        }
                        slept += 1;
                    }
                }
                self.layout();
                self.set_notice(&format!("{slept} tab{} asleep", if slept == 1 { "" } else { "s" }));
            }
            Command::ViewSource => {
                if let (Some(tab), Some(web)) = (self.w.tabs.get(self.w.active), self.page()) {
                    let url = tab.url.clone();
                    let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                        if let Some(html) = unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSString>()) {
                            dispatch(Event::Source(url.clone(), html.to_string()));
                        }
                    });
                    let js = "(document.doctype ? new XMLSerializer().serializeToString(document.doctype) + '\\n' : '') + document.documentElement.outerHTML";
                    unsafe { web.evaluateJavaScript_completionHandler(&ns(js), Some(&block)) };
                }
            }
            Command::ClearSiteData => self.clear_site_data(),
            Command::ClearAllSiteData => self.clear_all_site_data(),
        }
    }

    pub(super) fn set_notice(&mut self, text: &str) {
        self.w.notice = text.to_string();
        say(&self.w.window, text);
        self.notice_counter += 1;
        self.w.notice_seq = self.notice_counter;
        let seq = self.w.notice_seq;
        self.refresh_status();
        let when = dispatch2::DispatchTime::NOW.time(3_000_000_000);
        let _ = dispatch2::DispatchQueue::main().after(when, move || dispatch(Event::ClearNotice(seq)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_through_tabs() {
        // Tabs 3 and 1 are in a closed folder, shown before the loose ones.
        let (all, shown) = ([3, 1, 0, 2, 4], [0, 2, 4]);
        let go = |active, forward| step(&all, &shown, active, forward);
        assert_eq!([0, 2, 4].map(|t| go(t, true)), [Some(2), Some(4), Some(0)]);
        assert_eq!([0, 2, 4].map(|t| go(t, false)), [Some(4), Some(0), Some(2)]);
        // From inside the folder: on to the first loose tab, or back to the last.
        assert_eq!((go(1, true), go(3, true), go(3, false), go(1, false)), (Some(0), Some(0), Some(4), Some(4)));
        // Everything is in closed folders: through those.
        assert_eq!((step(&all, &[], 4, true), step(&all, &[], 3, true)), (Some(3), Some(1)));
        // Nowhere to go.
        assert_eq!((step(&[], &[], 0, true), step(&[5], &[5], 5, false), step(&[5], &[], 5, true)), (None, None, None));
        // The active tab is not known here (it never is, but must not matter).
        assert_eq!(step(&all, &shown, 9, true), Some(0));
    }

    #[test]
    fn moving_a_tab_stays_in_its_folder() {
        let shown = [3, 1, 0, 2];
        let folder = |t: usize| (t == 3 || t == 1).then_some(7);
        assert_eq!(swap_with(&shown, 1, true, folder), Some(3));
        assert_eq!(swap_with(&shown, 2, true, folder), Some(0));
        assert_eq!((swap_with(&shown, 0, true, folder), swap_with(&shown, 1, false, folder)), (None, None));
        assert_eq!((swap_with(&shown, 3, true, folder), swap_with(&shown, 2, false, folder)), (None, None));
        // Hidden in a closed folder: nothing moves.
        assert_eq!(swap_with(&shown, 5, true, folder), None);
    }
}
