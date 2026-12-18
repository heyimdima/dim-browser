//! Docked DevTools pane (see crate::devtools for the protocol bridge).

use super::{Dim, cs, trace, views::*};
use crate::{
    devtools::{self, Event, OWN_ID_BASE, PageObserver},
    handlers::DimClient,
    theme::*,
};
use cef::*;

const RESIZE_PREFIX: &str = "__dim_resize__:";

/// Injected into the DevTools frontend: a 5px grab handle on its left edge
/// that reports the pointer's screen x while dragging. (Views can't take
/// mouse drags, but the frontend page can — and keeps receiving them via
/// pointer capture even outside its own bounds.)
const RESIZER_JS: &str = r#"(() => {
  if (window.__dimResizer) return; window.__dimResizer = 1;
  const h = document.createElement('div');
  h.style.cssText = 'position:fixed;left:0;top:0;bottom:0;width:5px;cursor:col-resize;z-index:2147483647';
  document.documentElement.appendChild(h);
  h.addEventListener('pointerdown', e => {
    h.setPointerCapture(e.pointerId);
    const move = ev => console.log('__dim_resize__:' + ev.screenX);
    const up = () => { h.removeEventListener('pointermove', move); h.removeEventListener('pointerup', up); };
    h.addEventListener('pointermove', move); h.addEventListener('pointerup', up);
  });
})();"#;

impl Dim {
    pub(super) fn toggle_devtools(&mut self) {
        let Some(id) = self.active else { return };
        if self.tab(id).is_some_and(|t| t.devtools.is_some()) {
            self.close_devtools(id);
        } else {
            self.open_devtools(id, None);
        }
    }

    /// Open (or focus) the docked DevTools for `id`; `inspect` reveals the
    /// element at that page point once the frontend is connected.
    pub(super) fn open_devtools(&mut self, id: u32, inspect: Option<Point>) {
        let Some(t) = self.tab_mut(id) else { return };
        if t.browser.is_none() {
            return;
        }
        let wants_inspect = inspect.is_some();
        t.devtools_inspect = inspect;
        if let Some(v) = t.devtools.clone() {
            v.request_focus();
            if t.devtools_reg.is_some() && wants_inspect {
                self.inspect_pending(id);
            }
            return;
        }
        let Some(url) = devtools::frontend_url(id) else {
            self.set_notice("devtools: could not open local bridge");
            return;
        };
        let settings = BrowserSettings {
            background_color: BG,
            ..Default::default()
        };
        let view = browser_view_create(
            Some(&mut DimClient::new()),
            Some(&cs(&url)),
            Some(&settings),
            None,
            None,
            Some(&mut DimBrowserViewDelegate::new(None, Some(id))),
        );
        let (Some(view), Some(c)) = (view, &self.chrome) else { return };
        add(&c.devtools_holder, &view);
        if let Some(t) = self.tab_mut(id) {
            t.devtools = Some(view.clone());
        }
        self.refresh_devtools_pane();
        view.request_focus();
    }

    pub(super) fn close_devtools(&mut self, id: u32) {
        devtools::forget(id);
        let Some(t) = self.tab_mut(id) else { return };
        let view = t.devtools.take();
        let reg = t.devtools_reg.take();
        t.devtools_browser = None;
        t.devtools_inspect = None;
        let host = t.browser.as_ref().and_then(|b| b.host());
        // Leave the page as we found it: a paused debugger or a device
        // emulation must not outlive the panel.
        if let Some(h) = &host {
            for (n, m) in ["Debugger.disable", "Overlay.disable", "Emulation.clearDeviceMetricsOverride"]
                .iter()
                .enumerate()
            {
                let msg = format!(r#"{{"id":{},"method":"{m}"}}"#, OWN_ID_BASE + 100 + n as i64);
                h.send_dev_tools_message(Some(msg.as_bytes()));
            }
        }
        drop(reg);
        if let (Some(v), Some(c)) = (view, &self.chrome) {
            c.devtools_holder.remove_child_view(Some(&mut v.view()));
        }
        self.refresh_devtools_pane();
        self.focus_page();
    }

    pub(super) fn on_devtools_event(&mut self, event: Event) {
        match event {
            Event::Connected(id) => {
                trace!("[dim] devtools connected for tab {id}");
                let host = self.tab(id).and_then(|t| t.browser.as_ref()).and_then(|b| b.host());
                let Some(h) = host else { return };
                let reg = h.add_dev_tools_message_observer(Some(&mut PageObserver::new(id)));
                if let Some(t) = self.tab_mut(id) {
                    t.devtools_reg = reg;
                }
                if self.tab(id).is_some_and(|t| t.devtools_inspect.is_some()) {
                    // Normally fired when the Elements panel asks for the DOM
                    // (below); this is just a fallback.
                    let mut task = InspectTask::new(id);
                    post_delayed_task(ThreadId::UI, Some(&mut task), 4000);
                }
            }
            Event::ToPage(id, msg) => {
                // The Elements panel is ready once it requests the document.
                if msg.contains("\"DOM.getDocument\"") && self.tab(id).is_some_and(|t| t.devtools_inspect.is_some()) {
                    let mut task = InspectTask::new(id);
                    post_delayed_task(ThreadId::UI, Some(&mut task), 250);
                }
                if let Some(h) = self.tab(id).and_then(|t| t.browser.as_ref()).and_then(|b| b.host()) {
                    h.send_dev_tools_message(Some(msg.as_bytes()));
                }
            }
            Event::Disconnected(id) => {
                if let Some(t) = self.tab_mut(id) {
                    t.devtools_reg = None;
                }
            }
        }
    }

    /// Ask the page which node is at the pending point.
    pub(super) fn inspect_pending(&mut self, id: u32) {
        let Some(t) = self.tab(id) else { return };
        let (Some(p), Some(h)) = (t.devtools_inspect.clone(), t.browser.as_ref().and_then(|b| b.host())) else { return };
        let msg = format!(
            r#"{{"id":{},"method":"DOM.getNodeForLocation","params":{{"x":{},"y":{},"includeUserAgentShadowDOM":false}}}}"#,
            OWN_ID_BASE + 1,
            p.x,
            p.y
        );
        h.send_dev_tools_message(Some(msg.as_bytes()));
    }

    pub(super) fn on_devtools_reply(&mut self, id: u32, msg_id: i64, json: &str) {
        trace!("[dim] devtools reply {msg_id}: {}", &json[..json.len().min(200)]);
        if msg_id != OWN_ID_BASE + 1 {
            return;
        }
        let node = serde_json::from_str::<serde_json::Value>(json)
            .ok()
            .and_then(|v| v["result"]["backendNodeId"].as_i64());
        if let Some(node) = node {
            // Pretend the user picked it with the frontend's inspect tool.
            devtools::to_frontend(
                id,
                format!(r#"{{"method":"Overlay.inspectNodeRequested","params":{{"backendNodeId":{node}}}}}"#),
            );
        }
        if let Some(t) = self.tab_mut(id) {
            t.devtools_inspect = None;
        }
    }

    /// Frontend finished loading: add the resize handle.
    pub(super) fn on_devtools_loaded(&mut self, browser: i32) {
        let frame = self
            .tabs
            .iter()
            .find(|t| t.devtools_browser.as_ref().map(|b| b.identifier()) == Some(browser))
            .and_then(|t| t.devtools_browser.as_ref())
            .and_then(|b| b.main_frame());
        if let Some(f) = frame {
            f.execute_java_script(Some(&cs(RESIZER_JS)), None, 0);
        }
    }

    /// `message` came from a DevTools frontend's console: handle resize drags.
    pub(super) fn on_devtools_console(&mut self, message: &str) -> bool {
        let Some(x) = message.strip_prefix(RESIZE_PREFIX).and_then(|x| x.trim().parse::<f64>().ok()) else {
            return false;
        };
        let Some(w) = &self.window else { return true };
        let b = w.bounds();
        let width = (b.x + b.width - x.round() as i32).clamp(280, (b.width - 320).max(280));
        if width != DEVTOOLS_W.get() {
            DEVTOOLS_W.set(width);
            self.refresh_devtools_pane();
        }
        true
    }

    pub(super) fn refresh_devtools_pane(&self) {
        let Some(c) = &self.chrome else { return };
        let mut shown = false;
        for t in &self.tabs {
            if let Some(v) = &t.devtools {
                let show = Some(t.id) == self.active;
                v.set_visible(show as i32);
                shown |= show;
            }
        }
        // Only re-lay-out the body when the pane appeared, went or resized.
        let state = (shown, DEVTOOLS_W.get());
        if c.shown_devtools.replace(Some(state)) == Some(state) {
            return;
        }
        c.divider.set_visible(shown as i32);
        c.devtools_pane.set_visible(shown as i32);
        if shown {
            // Views built while hidden lose their colors when first shown.
            c.dt_header.set_background_color(SURFACE);
            c.dt_label.set_background_color(SURFACE);
            c.dt_label.set_enabled_text_colors(TEXT_FAINT);
            c.dt_close.set_background_color(CHIP);
            c.dt_close.set_enabled_text_colors(TEXT_MUTED);
            c.dt_close.set_text_color(ButtonState::HOVERED, TEXT);
        }
        c.devtools_pane.invalidate_layout();
        c.body.invalidate_layout();
        c.body.layout();
    }

    pub(super) fn is_devtools_browser(&self, browser: i32) -> bool {
        self.tabs
            .iter()
            .any(|t| t.devtools_browser.as_ref().map(|b| b.identifier()) == Some(browser))
    }
}

wrap_task! {
    struct InspectTask {
        tab: u32,
    }

    impl Task {
        fn execute(&self) {
            super::dispatch(super::Action::DevToolsInspect(self.tab));
        }
    }
}
