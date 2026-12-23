//! Changes made in the Settings window.

use super::*;

impl App {
    /// Save the settings and let every window (and Settings) follow.
    pub(super) fn config_changed(&mut self) {
        self.config.save(&self.data_dir);
        self.each_win(|a| {
            a.w.peeking = false;
            a.animated(|b| b.layout());
        });
    }

    /// Apply one change from the Settings window straight away.
    pub(super) fn setting_changed(&mut self, tag: isize) {
        let Some(ui) = &self.settings else { return };
        match tag {
            settings::TABS => self.config.vertical_tabs = ui.tabs_vertical(),
            settings::SIDEBAR => self.config.sidebar_visible = ui.sidebar_open(),
            settings::MOTION => self.config.motion = ui.motion_on(),
            settings::SEARCH | settings::CUSTOM => {
                if let Some(url) = ui.search_url() {
                    self.config.search_url = url;
                    omnibox::set_search_url(&self.config.search_url);
                } else {
                    // "Custom…" chosen but nothing typed yet: show the field.
                    ui.show_custom(true);
                    ui.window.makeFirstResponder(Some(&ui.custom));
                    return;
                }
            }
            settings::BLOCK => {
                let on = ui.block_on();
                self.set_blocking(on);
            }
            settings::UPDATES => {
                self.config.check_for_updates = ui.updates_on();
                if let Some(updater) = &self.updater {
                    updater.set_automatic(self.config.check_for_updates);
                }
            }
            t if (settings::PANE..settings::PANE + settings::PANES.len() as isize).contains(&t) => return ui.show_pane((t - settings::PANE) as usize),
            settings::DEFAULT_BROWSER => return self.handle(Event::MakeDefault),
            settings::CHECK_NOW => return self.run(Command::CheckForUpdates),
            settings::SHOW_HISTORY => return self.run(Command::ShowHistory),
            settings::CLEAR_DATA => return self.run(Command::ClearAllSiteData),
            settings::CLEAR_HISTORY => {
                if self.confirm("Clear all browsing history?", "This cannot be undone.", "Clear History") {
                    self.run(Command::ClearHistory);
                }
                return;
            }
            settings::OPEN_FOLDER => {
                NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&ns(&self.data_dir.to_string_lossy())));
                return;
            }
            // Extensions pane: the same actions as the Extensions menu.
            t if t >= settings::EXT_BRIDGE => return self.ext_menu_action(5),
            t if t >= settings::EXT_ADD_FOLDER => return self.ext_menu_action(3),
            t if t >= settings::EXT_ADD_SAFARI => return self.ext_menu_action(((t - settings::EXT_ADD_SAFARI) << 8) | 4),
            t if t >= settings::EXT_REMOVE => return self.ext_menu_action(((t - settings::EXT_REMOVE) << 8) | 2),
            t if t >= settings::EXT_TOGGLE => return self.ext_menu_action(((t - settings::EXT_TOGGLE) << 8) | 1),
            t if t >= settings::FORGET => {
                // Forget one site permission; the site will ask again.
                let row = ui.rows.borrow().get((t - settings::FORGET) as usize).cloned();
                if let Some((origin, what)) = row {
                    perms::forget(&origin, &what);
                    ui.sync_permissions();
                }
                return;
            }
            settings::OPEN_FILE => {
                self.config.save(&self.data_dir);
                let path = Config::path(&self.data_dir);
                NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&ns(&path.to_string_lossy())));
                return;
            }
            _ => return,
        }
        self.config.save(&self.data_dir);
        // Settings are shared, so every window follows.
        self.each_win(|a| {
            a.w.peeking = false;
            a.animated(|b| b.layout());
        });
    }
}
