//! Requests from the control socket (`dimctl`, `dim <url>`). Runs on the UI
//! thread like everything else.

use super::{Dim, cs, us};
use crate::{
    commands::{self, Command},
    omnibox,
};
use cef::*;
use serde_json::{Value, json};

/// Input synthesis and JS evaluation are for testing/automation: only in
/// debug builds or when explicitly enabled.
fn automation_allowed() -> bool {
    cfg!(debug_assertions) || std::env::var_os("DIM_ALLOW_CONTROL").is_some()
}

fn ok(extra: Value) -> String {
    let mut v = json!({ "ok": true });
    if let (Some(o), Value::Object(e)) = (v.as_object_mut(), extra) {
        o.extend(e);
    }
    v.to_string()
}

fn rect(b: Rect) -> [i32; 4] {
    [b.x, b.y, b.width, b.height]
}

fn err(msg: &str) -> String {
    json!({ "ok": false, "error": msg }).to_string()
}

impl Dim {
    pub(super) fn control(&mut self, req: &str) -> String {
        let (verb, arg) = req.split_once(' ').unwrap_or((req, ""));
        let arg = arg.trim();
        let gated = matches!(verb, "key" | "type" | "click" | "move" | "eval" | "eval-devtools" | "hover" | "sleep-idle");
        if gated && !automation_allowed() {
            return err("automation disabled (set DIM_ALLOW_CONTROL=1)");
        }
        // Synthesized input only reaches the key window.
        if matches!(verb, "key" | "type" | "click" | "move") {
            if let Some(w) = self.window.as_ref().filter(|w| w.is_active() == 0) {
                w.activate();
            }
        }
        match verb {
            "state" => self.state_json().to_string(),
            "open" | "open-bg" => {
                if arg.is_empty() {
                    return err("usage: open <url>");
                }
                let url = omnibox::classify(arg).to_url();
                let id = self.open_tab(url, verb == "open");
                if verb == "open" {
                    if let Some(w) = &self.window {
                        w.activate();
                    }
                }
                ok(json!({ "tab": id }))
            }
            "focus" => {
                if let Some(w) = &self.window {
                    w.show();
                    w.activate();
                }
                ok(json!({}))
            }
            "cmd" => match Command::from_name(arg) {
                Some(c) => {
                    self.run(c);
                    ok(json!({}))
                }
                None => err("unknown command"),
            },
            "key" => {
                let Some((code, flags)) = commands::parse_key(arg) else { return err("bad key") };
                match &self.window {
                    Some(w) => {
                        w.send_key_press(code, flags);
                        ok(json!({}))
                    }
                    None => err("no window"),
                }
            }
            "type" => {
                let Some(w) = self.window.clone() else { return err("no window") };
                for c in arg.chars() {
                    match commands::char_key(c) {
                        Some((code, flags)) => w.send_key_press(code, flags),
                        None => return err(&format!("can't type {c:?}")),
                    }
                }
                ok(json!({}))
            }
            "click" => {
                let mut it = arg.split_whitespace().filter_map(|n| n.parse::<i32>().ok());
                let (Some(x), Some(y)) = (it.next(), it.next()) else { return err("usage: click x y") };
                let Some(w) = &self.window else { return err("no window") };
                let b = w.bounds();
                w.send_mouse_move(b.x + x, b.y + y);
                w.send_mouse_events(MouseButtonType::LEFT, 1, 1);
                ok(json!({}))
            }
            "move" => {
                let mut it = arg.split_whitespace().filter_map(|n| n.parse::<i32>().ok());
                let (Some(x), Some(y)) = (it.next(), it.next()) else { return err("usage: move x y") };
                let Some(w) = &self.window else { return err("no window") };
                let b = w.bounds();
                w.send_mouse_move(b.x + x, b.y + y);
                ok(json!({}))
            }
            "eval" | "eval-devtools" => {
                let browser = if verb == "eval" {
                    self.active_browser()
                } else {
                    self.active_tab().and_then(|t| t.devtools_browser.clone())
                };
                let Some(frame) = browser.and_then(|b| b.main_frame()) else {
                    return err("no page");
                };
                // The result comes back through the console (dimctl console).
                let js = format!(
                    "try{{console.log('[eval] '+JSON.stringify((()=>{{return ({arg});}})()))}}catch(e){{console.log('[eval error] '+e)}}"
                );
                frame.execute_java_script(Some(&cs(&js)), None, 0);
                ok(json!({}))
            }
            "hover" => {
                // Pin a tab's hover state (synthetic mouse hover doesn't stick
                // while the real cursor is elsewhere).
                let Some(id) = arg.parse::<u32>().ok() else { return err("usage: hover <tab id>") };
                for t in self.tabs.iter_mut() {
                    t.hover_title = t.id == id;
                    t.hover_close = false;
                }
                self.refresh_all_tabs();
                ok(json!({}))
            }
            "sleep-idle" => {
                // Run the automatic idle-sleep pass now, treating tabs idle
                // for <secs> as eligible (tests; normally 15 minutes).
                let Some(secs) = arg.parse::<u64>().ok() else { return err("usage: sleep-idle <secs>") };
                self.sleep_after = std::time::Duration::from_secs(secs);
                self.sleep_idle_tabs(self.sleep_after, true);
                ok(json!({}))
            }
            "inspect" => {
                let mut it = arg.split_whitespace().filter_map(|n| n.parse::<i32>().ok());
                let (Some(x), Some(y)) = (it.next(), it.next()) else { return err("usage: inspect x y") };
                match self.active {
                    Some(id) => {
                        self.open_devtools(id, Some(Point { x, y }));
                        ok(json!({}))
                    }
                    None => err("no tab"),
                }
            }
            "console" => {
                let lines: Vec<&String> = self.console.iter().collect();
                ok(json!({ "console": lines }))
            }
            "quit" => {
                self.quit();
                ok(json!({}))
            }
            _ => err("unknown request"),
        }
    }

    fn state_json(&self) -> Value {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "title": t.title,
                    "url": if t.url.starts_with("data:") { "dim:start" } else { &t.url },
                    "active": Some(t.id) == self.active,
                    "loading": t.loading,
                    "created": t.view.is_some(),
                    "sleeping": t.view.is_none(),
                    "has_icon": t.has_favicon,
                    "icon_origin": t.icon_origin,
                    "view_visible": t.view.as_ref().map(|v| v.is_visible() != 0),
                    "view_bounds": t.view.as_ref().map(|v| rect(v.bounds())),
                    "devtools": t.devtools.is_some(),
                    "devtools_connected": t.devtools_reg.is_some(),
                    "error": t.load_error.as_ref().map(|e| e.1.clone()),
                    "label": us(&t.title_btn.text()),
                    "label_bounds": rect(t.title_btn.bounds()),
                    "panel_bounds": rect(t.panel.bounds()),
                    "close_bounds": rect(t.close_btn.bounds()),
                    "close_visible": t.close_btn.is_visible() != 0,
                    "close_text": us(&t.close_btn.text()),
                    "hover": t.hover_title || t.hover_close,
                    "hint": super::tabs::tab_hint(self.index_of(t.id).unwrap_or(0), self.tabs.len()),
                    "slot": us(&t.close_btn.text()),
                })
            })
            .collect();
        let palette = self.palette.as_ref().map(|p| {
            json!({
                "open": p.open,
                "mode": format!("{:?}", p.mode),
                "text": us(&p.input.text()),
                "selected": p.selected,
                "items": p.items.iter().map(|i| i.label(80)).collect::<Vec<_>>(),
            })
        });
        let window = self.window.as_ref().map(|w| {
            let b = w.bounds();
            json!({
                "bounds": { "x": b.x, "y": b.y, "width": b.width, "height": b.height },
                "active": w.is_active() != 0,
                "fullscreen": w.is_fullscreen() != 0,
                "devtools_width": self.chrome.as_ref().filter(|c| c.devtools_pane.is_visible() != 0).map(|c| c.devtools_pane.bounds().width),
                "focused": w.focused_view().map(|v| us(&v.type_string())),
            })
        });
        let status = self.chrome.as_ref().map(|c| {
            json!({
                "address": us(&c.address.text()),
                "plus": format!("{:?} bg={:08X} vis={}", rect(c.new_tab.bounds()), c.new_tab.background_color(), c.new_tab.is_visible()),
                "notice": us(&c.notice.text()),
                "info": us(&c.info.text()),
            })
        });
        json!({
            "ok": true,
            "tabs": tabs,
            "palette": palette,
            "window": window,
            "status": status,
            "prompt": self.prompts.queue.front().map(|p| p.origin.clone()),
            "layout": json!({
                "vertical_tabs": self.config.vertical_tabs,
                "sidebar_visible": self.chrome.as_ref().is_some_and(|c| c.sidebar.is_visible() != 0),
                "tabbar_visible": self.chrome.as_ref().is_some_and(|c| c.tabbar.is_visible() != 0),
                "content": self.chrome.as_ref().map(|c| rect(c.content.bounds())),
            }),
            "drag_regions": super::DRAG_REGIONS.with(|r| r.borrow().clone()),
            "find": self.find.map(|(i, n)| json!({ "index": i, "count": n })),
        })
    }
}
