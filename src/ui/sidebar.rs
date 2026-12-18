//! Tab placement: the top tab bar (default) or a hideable left sidebar,
//! like Arc. The same tab widgets move between the two strips.

use super::{Dim, tabs::Tab, views::*};
use cef::*;

impl Dim {
    pub(super) fn vertical_tabs(&self) -> bool {
        self.config.vertical_tabs
    }

    /// The strip tab panels belong in right now.
    pub(super) fn strip(&self) -> Option<&Panel> {
        self.chrome.as_ref().map(|c| if self.config.vertical_tabs { &c.sidestrip } else { &c.tabstrip })
    }

    /// Per-layout styling of one tab's widgets.
    pub(super) fn style_tab(&self, t: &Tab) {
        let side = self.config.vertical_tabs;
        // Top bar: hairline between tabs, accent underline, centered title.
        // Sidebar: plain rows, title next to the icon.
        t.sep.set_visible((!side) as i32);
        t.indicator.set_visible((!side) as i32);
        t.title_btn.set_horizontal_alignment(if side { HorizontalAlignment::LEFT } else { HorizontalAlignment::CENTER });
        t.look.replace(None);
    }

    /// Bring bars, sidebar and tab placement in line with the settings.
    pub(super) fn apply_tab_layout(&mut self) {
        let Some(c) = &self.chrome else { return };
        let side = self.config.vertical_tabs;
        let bars = !self.fullscreen;
        let sidebar = side && self.config.sidebar_visible && bars;
        SIDEBAR_W.set(self.config.sidebar_width);
        if c.tabs_in_sidebar.replace(side) != side {
            let (from, to) = if side { (&c.tabstrip, &c.sidestrip) } else { (&c.sidestrip, &c.tabstrip) };
            for t in &self.tabs {
                from.remove_child_view(Some(&mut t.panel.view()));
            }
            for t in &self.tabs {
                to.add_child_view(Some(&mut t.panel.view()));
            }
        }
        for t in &self.tabs {
            self.style_tab(t);
        }
        c.tabbar.set_visible((bars && !side) as i32);
        c.sidebar.set_visible(sidebar as i32);
        c.side_rule.set_visible(sidebar as i32);
        c.paint_static();
        c.sidestrip.invalidate_layout();
        c.side_scroll.invalidate_layout();
        c.sidebar.invalidate_layout();
        c.body.invalidate_layout();
        c.body.layout();
        if let Some(w) = &self.window {
            w.layout();
        }
        // Tab widths depend on the layout: force a recompute.
        TAB_W.set(0);
        self.relayout();
        self.refresh_all_tabs();
    }

    pub(super) fn toggle_vertical_tabs(&mut self) {
        self.config.vertical_tabs = !self.config.vertical_tabs;
        if self.config.vertical_tabs {
            self.config.sidebar_visible = true;
        }
        self.config.save(&self.data_dir);
        self.apply_tab_layout();
    }

    /// ⇧⌘S: show/hide the sidebar. From the top-bar layout it switches to
    /// the sidebar layout first.
    pub(super) fn toggle_sidebar(&mut self) {
        if !self.config.vertical_tabs {
            self.config.vertical_tabs = true;
            self.config.sidebar_visible = true;
        } else {
            self.config.sidebar_visible = !self.config.sidebar_visible;
        }
        self.config.save(&self.data_dir);
        self.apply_tab_layout();
    }
}
