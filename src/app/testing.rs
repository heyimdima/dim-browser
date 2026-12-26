//! The control socket's verbs (see `control.rs`), used by the tests.

use super::*;
use objc2::Message;

/// Everything VoiceOver can reach under `view`, web pages aside.
fn ax_elements(view: &NSView, into: &mut Vec<Retained<NSView>>) {
    if view.isHiddenOrHasHiddenAncestor() || view.downcast_ref::<WKWebView>().is_some() {
        return;
    }
    if view.isAccessibilityElement() {
        into.push(view.retain());
    }
    for child in view.accessibilityChildren().iter().flat_map(|c| c.iter()) {
        if let Some(v) = child.downcast_ref::<NSView>() {
            ax_elements(v, into);
        }
    }
}

fn ax_name(v: &NSView) -> String {
    v.accessibilityLabel().map(|s| s.to_string()).unwrap_or_default()
}

fn ax_value(v: &NSView) -> String {
    let value = v.accessibilityValue();
    let value = value.as_deref();
    value.and_then(|v| v.downcast_ref::<NSNumber>()).map(|n| n.to_string()).or_else(|| value.and_then(|v| v.downcast_ref::<NSString>()).map(|s| s.to_string())).unwrap_or_default()
}

/// Every item of a menu and the menus in it.
fn menu_items(menu: &NSMenu) -> Vec<Retained<NSMenuItem>> {
    menu.itemArray().iter().flat_map(|i| std::iter::once(i.clone()).chain(i.submenu().map(|m| menu_items(&m)).unwrap_or_default())).collect()
}

const OK: &str = r#"{"ok":true}"#;

impl App {
    /// What is not as it should be in the window, once nothing moves. Asked
    /// after every step of a long run of random ones.
    fn faults(&self) -> Vec<String> {
        let mut out = Vec::new();
        let w = &self.w;
        let near = |a: NSRect, b: NSRect| {
            [(a.origin.x, b.origin.x), (a.origin.y, b.origin.y), (a.size.width, b.size.width), (a.size.height, b.size.height)].iter().all(|(a, b)| (a - b).abs() < 1.0)
        };
        let say = |r: NSRect| format!("[{:.0} {:.0} {:.0} {:.0}]", r.origin.x, r.origin.y, r.size.width, r.size.height);
        // The page: one, on screen, and as large as its card.
        let on_screen = self.on_screen();
        for (k, card) in self.cards().into_iter().enumerate() {
            let subviews = card.subviews();
            let pages: Vec<_> = subviews.iter().filter(|v| v.downcast_ref::<WKWebView>().is_some()).collect();
            let Some(&i) = on_screen.get(k) else {
                if !pages.is_empty() || k == 0 {
                    out.push(format!("{} pages in card {k}", pages.len()));
                }
                continue;
            };
            match &self.w.tabs[i].web {
            None => out.push("no page".into()),
            Some(web) => {
                if pages.len() != 1 || !std::ptr::eq::<NSView>(&*pages[0], &***web) {
                    out.push(format!("{} pages on screen", pages.len()));
                }
                // (Web Inspector takes some of the card's height.)
                if (web.frame().size.width - card.bounds().size.width).abs() > 1.0 || web.frame().origin.x.abs() > 1.0 {
                    out.push(format!("page {} in card {}", say(web.frame()), say(card.bounds())));
                }
                if web.isHidden() || web.alphaValue() < 1.0 {
                    out.push("page not visible".into());
                }
                // (Its fade out may outlast it, when it comes back before that is over.)
                if let Some(seen) = web.layer().and_then(|l| unsafe { l.presentationLayer() }).filter(|l| w.window.isVisible() && l.opacity() < 0.99) {
                    out.push(format!("page seen at {:.2}", seen.opacity()));
                }
            }
            }
        }
        out.extend(self.split_faults());
        // The card and the sidebar share the width.
        let (docked, size) = (self.config.vertical_tabs && self.config.sidebar_visible, w.root.bounds().size);
        let left = if docked { w.sidebar.frame().size.width } else { PAGE_GAP };
        let (first, last) = (w.content.frame(), self.cards()[on_screen.len().clamp(1, 2) - 1].frame());
        let card = rect(first.origin.x, first.origin.y, last.origin.x + last.size.width - first.origin.x, first.size.height);
        if (card.origin.x - left).abs() > 1.0 || (card.origin.x + card.size.width + PAGE_GAP - size.width).abs() > 1.0 {
            out.push(format!("card {} in a window {:.0} wide, sidebar {left:.0}", say(card), size.width));
        }
        let shown = docked || self.config.vertical_tabs && w.peeking;
        if w.sidebar.isHidden() == shown || shown && w.sidebar.frame().origin.x != 0.0 {
            out.push(format!("sidebar shown {} at {}, wanted {shown}", !w.sidebar.isHidden(), say(w.sidebar.frame())));
        }
        if w.side_peek.isHidden() == (shown && !docked) {
            out.push("the floating sidebar's back".into());
        }
        // Tabs: those of this space, in order, none over another.
        let order = self.display_order(false);
        if w.tabs.get(w.active).is_none_or(|t| t.space != w.space) {
            out.push(format!("tab {} of {} is not in space {}", w.active, w.tabs.len(), w.space));
        }
        let mut end = f64::MIN;
        for (i, tab) in w.tabs.iter().enumerate() {
            let pill = &tab.view.pill;
            if pill.isHidden() == order.contains(&i) {
                out.push(format!("tab {i} hidden {}", pill.isHidden()));
            }
            if tab.space >= w.spaces.len() || tab.folder.is_some_and(|f| !w.folders.iter().any(|d| d.id == f && d.space == tab.space)) {
                out.push(format!("tab {i} in space {} folder {:?}", tab.space, tab.folder));
            }
        }
        for &i in &order {
            let f = w.tabs[i].view.pill.frame();
            // (The two of a split are in one row.)
            if self.config.vertical_tabs && self.half(i) == Some(Half::Right) {
                continue;
            }
            let (from, to) = if self.config.vertical_tabs { (f.origin.y, f.origin.y + f.size.height) } else { (f.origin.x, f.origin.x + f.size.width) };
            if from < end {
                out.push(format!("tab {i} at {} over the one before", say(f)));
            }
            end = to;
        }
        if w.folders.len() != w.folder_views.len() || w.spaces.len() != w.space_chips.len() {
            out.push(format!("{} folders, {} rows; {} spaces, {} chips", w.folders.len(), w.folder_views.len(), w.spaces.len(), w.space_chips.len()));
        }
        out.extend(self.drawer_fault());
        if w.held.is_some() || w.drop_space.is_some() {
            out.push("a drag that never ended".into());
        }
        if !w.leaving.is_empty() || !w.deep.is_empty() || w.under.is_some() || w.fades.is_some() || w.awaited.is_some() {
            out.push(format!("left from a fade: {} pages, one under {}, still fading {}, awaited {}", w.leaving.len(), w.under.is_some(), w.fades.is_some(), w.awaited.is_some()));
        }
        // Ink is bare behind the pages that show it, and only there.
        let clear = [0, 1].map(|k| on_screen.get(k).is_some_and(|&i| matches!(w.tabs[i].internal, Some("welcome" | "start"))));
        if w.clear != clear {
            out.push(format!("bare ink {:?}, wanted {clear:?}", w.clear));
        }
        // Everything is on screen where it is meant to be, and still.
        let mut views: Vec<(Retained<NSView>, String)> = vec![(w.root.clone().into_super(), "root".into())];
        while let Some((view, path)) = views.pop() {
            if view.isHidden() || view.downcast_ref::<WKWebView>().is_some() {
                continue;
            }
            if let Some(layer) = view.layer()
                && let Some(seen) = unsafe { layer.presentationLayer() }
                && w.window.isVisible()
                && (!near(seen.frame(), layer.frame()) || (seen.opacity() - layer.opacity()).abs() > 0.01) {
                    out.push(format!("{path} seen at {} ({:.2}), is at {} ({:.2})", say(seen.frame()), seen.opacity(), say(layer.frame()), layer.opacity()));
                }
            for (i, v) in view.subviews().iter().enumerate() {
                let role = v.downcast_ref::<DimView>().map_or_else(|| v.class().name().to_string_lossy().into_owned(), |d| format!("{:?}", d.role()));
                views.push((v, format!("{path}/{role}{i}")));
            }
        }
        out
    }

    pub(super) fn control(&mut self, req: &str, reply: Sender<String>) {
        let (verb, rest) = req.split_once(' ').unwrap_or((req, ""));
        let ok = OK.to_string();
        let out = match verb {
            "state" => self.state_json(),
            "check" if self.test => {
                format!(r#"{{"ok":true,"faults":{}}}"#, serde_json::to_string(&self.faults()).unwrap_or_else(|_| "[]".into()))
            }
            // Slow motion, to look at an animation: 0.1 is a tenth as fast.
            "speed" if self.test => {
                let speed = rest.parse().unwrap_or(1.0);
                let held = self.w.held.as_ref().map(|h| h.window());
                for window in [Some(&*self.w.window), held].into_iter().flatten() {
                    if let Some(layer) = window.contentView().and_then(|v| v.layer()) {
                        layer.setSpeed(speed);
                    }
                }
                format!(r#"{{"ok":true,"held":{}}}"#, held.map_or(0, |w| w.windowNumber()))
            }
            "ink" => self.ink_control(rest),
            "ext" => {
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, ""));
                match what {
                    "add" => self.parse_extension(arg, false, true),
                    "add-safari" => self.parse_extension(arg, true, true),
                    "toggle" => self.ext_menu_action(((arg.parse::<isize>().unwrap_or(0)) << 8) | 1),
                    "remove" => self.ext_menu_action(((arg.parse::<isize>().unwrap_or(0)) << 8) | 2),
                    // What extensions hear when the Mac sleeps.
                    "bridge" => self.ext_menu_action(5),
                    "panel" => self.toggle_ext_panel(),
                    "switch" => self.click(Role::ExtSwitch, arg.parse().unwrap_or(0)),
                    "open" => self.click(Role::ExtRow, arg.parse().unwrap_or(0)),
                    "cross" => self.click(Role::ExtRemove, arg.parse().unwrap_or(0)),
                    "lock" => {
                        crate::native::lock("test");
                    }
                    // Run a script in the popup on show, as a click there would.
                    "popup-eval" => {
                        let Some(web) = self.ext_popup.as_ref().and_then(|p| unsafe { p.popupWebView() }) else {
                            let _ = reply.send(r#"{"ok":false,"error":"no popup"}"#.into());
                            return;
                        };
                        let block = RcBlock::new(move |value: *mut AnyObject, err: *mut NSError| {
                            let text = match unsafe { (value.as_ref(), err.as_ref()) } {
                                (_, Some(e)) => format!("error: {}", e.localizedDescription()),
                                (Some(v), _) => v.downcast_ref::<NSString>().map(|s| s.to_string()).unwrap_or_else(|| format!("{v:?}")),
                                _ => String::new(),
                            };
                            let _ = reply.send(format!(r#"{{"ok":true,"value":{}}}"#, json(&text)));
                        });
                        unsafe { web.evaluateJavaScript_completionHandler(&ns(arg), Some(&block)) };
                        return;
                    }
                    _ => {}
                }
                ok
            }
            "eval" => {
                let Some(web) = self.page() else {
                    let _ = reply.send(r#"{"ok":false,"error":"no tab"}"#.into());
                    return;
                };
                let js = format!(
                    "(()=>{{try{{const v=({});return JSON.stringify(v===undefined?null:v)}}catch(e){{return JSON.stringify({{error:String(e)}})}}}})()",
                    rest
                );
                let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                    let text = unsafe { value.as_ref() }
                        .and_then(|v| v.downcast_ref::<NSString>())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "null".into());
                    let _ = reply.send(format!(r#"{{"ok":true,"value":{text}}}"#));
                });
                unsafe { web.evaluateJavaScript_completionHandler(&ns(&js), Some(&block)) };
                return;
            }
            "quit" => {
                let _ = reply.send(ok);
                self.run(Command::Quit);
                return;
            }
            _ => self
                .control_basics(verb, rest)
                .or_else(|| self.control_tabs(verb, rest))
                .or_else(|| self.control_pointer(verb, rest))
                .or_else(|| self.control_window(verb, rest))
                .or_else(|| self.control_settings(verb, rest))
                .unwrap_or_else(|| r#"{"ok":false,"error":"unknown verb"}"#.into()),
        };
        let _ = reply.send(out);
    }

    /// Addresses, commands and typing. (`None`: not one of these.)
    fn control_basics(&mut self, verb: &str, rest: &str) -> Option<String> {
        let ok = OK.to_string();
        Some(match verb {
            "open" | "open-bg" => {
                let url = omnibox::classify(rest).to_url();
                self.add_tab(Some(&url), None, verb == "open-bg");
                self.layout();
                ok
            }
            // What VoiceOver finds in the window, or pressing one of it.
            "ax" => {
                let mut all = Vec::new();
                ax_elements(self.w.root.as_ref(), &mut all);
                match rest.strip_prefix("press ") {
                    None => {
                        let all: Vec<String> = all.iter().map(|v| format!("[{},{},{}]", json(&v.accessibilityRole().map(|r| r.to_string()).unwrap_or_default()), json(&ax_name(v)), json(&ax_value(v)))).collect();
                        format!("[{}]", all.join(","))
                    }
                    Some(name) => match all.iter().find(|v| ax_name(v) == name) {
                        Some(v) => format!(r#"{{"ok":{}}}"#, v.accessibilityPerformPress()),
                        None => r#"{"ok":false,"error":"nothing by that name"}"#.into(),
                    },
                }
            }
            "cmd" => match Command::from_name(rest) {
                Some(cmd) => {
                    self.run(cmd);
                    ok
                }
                None => r#"{"ok":false,"error":"unknown command"}"#.into(),
            },
            "type" => {
                if self.w.palette.open {
                    let text = format!("{}{}", self.palette_text(), rest);
                    set_text(&self.w.palette.input, &text);
                    // Caret at the end, as after real typing.
                    if let Some(editor) = self.w.palette.input.currentEditor() {
                        editor.setSelectedRange(NSRange::new(text.encode_utf16().count(), 0));
                    }
                    self.palette_changed();
                    ok
                } else {
                    r#"{"ok":false,"error":"palette is closed"}"#.into()
                }
            }
            "key" => {
                let key = match rest {
                    "enter" => Some(Key::Enter(false)),
                    "shift+enter" => Some(Key::Enter(true)),
                    "esc" | "escape" => Some(Key::Escape),
                    "up" => Some(Key::Up),
                    "down" => Some(Key::Down),
                    _ => None,
                };
                match key {
                    Some(k) => {
                        self.palette_key(k);
                        ok
                    }
                    None => r#"{"ok":false,"error":"unknown key"}"#.into(),
                }
            }
            "settext" => {
                if self.w.palette.open {
                    set_text(&self.w.palette.input, rest);
                    self.palette_changed();
                }
                ok
            }
            "dialog" => {
                // dialog <button> [mute] [text]: answer the sheet on the window.
                let mut parts = rest.splitn(3, ' ');
                let button = parts.next().and_then(|b| b.parse().ok()).unwrap_or(0);
                let mute = parts.next() == Some("mute");
                if crate::dialogs::press(&self.w.window, button, mute, parts.next()) { ok } else { r#"{"ok":false,"error":"no dialog"}"#.into() }
            }
            _ => return None,
        })
    }

    /// Tabs, folders and spaces, and their right-click menus. (`None`: not one of these.)
    fn control_tabs(&mut self, verb: &str, rest: &str) -> Option<String> {
        let ok = OK.to_string();
        Some(match verb {
            "folder" => {
                let mut parts = rest.splitn(3, ' ');
                let (what, a1, a2) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let id: u32 = a1.parse().unwrap_or(0);
                match what {
                    "new" => {
                        self.new_folder(&format!("{a1} {a2}"));
                    }
                    "toggle" => self.click(Role::Folder, id),
                    "rename" => self.rename_folder(id, a2),
                    // Naming in place: folder name <id>, type <text>, end, cancel.
                    "name" => self.start_naming(Named::Folder(id)),
                    "type" => {
                        if let Some((_, field)) = &self.w.naming {
                            set_text(field, format!("{a1} {a2}").trim());
                        }
                        self.handle(Event::NameText);
                    }
                    "end" | "cancel" => self.finish_naming(what == "end"),
                    "delete" => self.delete_folder(id),
                    // folder put <tab index> <folder id | none>
                    "put" => {
                        self.set_folder(id as usize, a2.parse().ok());
                        self.layout();
                        self.save_session();
                    }
                    _ => {}
                }
                ok
            }
            "space" => {
                let mut parts = rest.splitn(3, ' ');
                let (what, a1, a2) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let index: usize = a1.parse().unwrap_or(0);
                match what {
                    "new" => self.new_space(&format!("{a1} {a2}")),
                    "switch" => self.switch_space(index),
                    "rename" => self.rename_space(index, a2),
                    // (Then folder type, end and cancel.)
                    "name" => self.start_naming(Named::Space(index)),
                    "delete" => self.delete_space(index),
                    // (Of the one whose panel is open.)
                    "opacity" => self.fade_space(a1.parse().unwrap_or(0.0), true),
                    "color" => self.color_space(index, a2.parse().unwrap_or(0)),
                    "panel" => self.toggle_space_panel(index),
                    "click" => self.click(Role::Space, index as u32),
                    "swipe" => {
                        let dx: f64 = a1.parse().unwrap_or(0.0);
                        self.space_scroll(dx / 2.0, true, true, false);
                        self.space_scroll(dx / 2.0, false, true, false);
                    }
                    "wheel" => self.space_scroll(wheel_step(0.0, a1.parse().unwrap_or(0.0), false), false, false, false),
                    _ => {}
                }
                ok
            }
            "tab" => {
                // tab move-space <tab index> <space> | tab move-window <tab index> <number|new>
                let mut parts = rest.split(' ');
                let (what, i, arg) = (parts.next().unwrap_or(""), parts.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0), parts.next().unwrap_or(""));
                match what {
                    "move-space" => self.move_tab_to_space(i, arg.parse().unwrap_or(0)),
                    "move-window" => self.move_tab_to_window(i, arg.parse::<isize>().ok()),
                    _ => {}
                }
                ok
            }
            "drag-hold" => {
                // drag-hold <tab index> <x> <y>: like drag-tab but the
                // button stays down (drag-tab ends it), to inspect the preview.
                let v: Vec<f64> = rest.split(' ').filter_map(|p| p.parse().ok()).collect();
                if let (Some(id), true) = (self.w.tabs.get(v.first().copied().unwrap_or(0.0) as usize).map(|t| t.id), v.len() >= 3) {
                    let h = self.w.root.bounds().size.height;
                    self.tab_drag(id, v[1] - 20.0, h - v[2] - 20.0, false);
                    self.tab_drag(id, v[1], h - v[2], false);
                }
                ok
            }
            "drag-tab" => {
                // drag-tab <tab index> <x> <y>  (window point, top-left origin)
                let v: Vec<f64> = rest.split(' ').filter_map(|p| p.parse().ok()).collect();
                let (Some(id), true) = (self.w.tabs.get(v.first().copied().unwrap_or(0.0) as usize).map(|t| t.id), v.len() >= 3) else {
                    return Some(r#"{"ok":false,"error":"usage: drag-tab index x y"}"#.into());
                };
                let h = self.w.root.bounds().size.height;
                self.tab_drag(id, v[1] - 20.0, h - v[2] - 20.0, false);
                self.tab_drag(id, v[1], h - v[2], false);
                self.tab_drag(id, v[1], h - v[2], true);
                ok
            }
            // context <tab|folder> <index or id>: right-click it.
            // pick <title>: choose from the menu that gave, or from a space's
            // panel (space panel <index>).
            "context" => {
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, "0"));
                let n: u32 = arg.parse().unwrap_or(0);
                match what {
                    "folder" => self.item_context_menu(Role::Folder, n),
                    _ => {
                        if let Some(id) = self.w.tabs.get(n as usize).map(|t| t.id) {
                            self.item_context_menu(Role::Tab, id);
                        }
                    }
                }
                let titles: Vec<String> = self.context_menu.iter().flat_map(|m| menu_items(m)).map(|i| i.title().to_string()).collect();
                format!(r#"{{"ok":true,"items":{}}}"#, serde_json::to_string(&titles).unwrap_or_else(|_| "[]".into()))
            }
            "pick" => {
                let part = matches!(self.w.drawer.open(), Some(Panel::Space(_))).then(|| self.w.space_panel.parts.borrow().iter().find(|(says, _)| says == rest).map(|(_, v)| (v.role(), v.arg()))).flatten();
                if let Some((role, arg)) = part {
                    self.click(role, arg);
                    return Some(ok);
                }
                let item = self.context_menu.iter().flat_map(|m| menu_items(m)).find(|i| i.title().to_string() == rest);
                if let Some((item, action)) = item.and_then(|i| i.action().map(|a| (i, a))) {
                    let app = NSApplication::sharedApplication(self.mtm);
                    let target = item.target();
                    unsafe { app.sendAction_to_from(action, target.as_deref(), Some(&item)) };
                }
                ok
            }
            _ => return None,
        })
    }

    /// What the mouse does. (`None`: not one of these.)
    fn control_pointer(&mut self, verb: &str, rest: &str) -> Option<String> {
        let ok = OK.to_string();
        Some(match verb {
            "click" => {
                let role = match rest.split(' ').next().unwrap_or("") {
                    "tab" => Some(Role::Tab),
                    "close" => Some(Role::TabClose),
                    "sound" => Some(Role::TabSound),
                    "plus" => Some(Role::NewTab),
                    "back" => Some(Role::Back),
                    "forward" => Some(Role::Forward),
                    "reload" => Some(Role::Reload),
                    "address" => Some(Role::Address),
                    "ext" => Some(Role::ExtAction),
                    _ => None,
                };
                let index: usize = rest.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                let id = if role == Some(Role::ExtAction) { index as u32 } else { self.w.tabs.get(index).map(|t| t.id).unwrap_or(0) };
                match role {
                    Some(r) => {
                        self.click(r, id);
                        ok
                    }
                    None => r#"{"ok":false,"error":"unknown target"}"#.into(),
                }
            }
            "wheel" => {
                // Turn a plain mouse wheel by this many lines, over the middle
                // of the page or the given part of it (0 to 1):
                // wheel dy [dx [shift|control|command [x y]]]
                let n = |i: usize| rest.split(' ').nth(i).and_then(|v| v.parse::<f64>().ok());
                let flags = match rest.split(' ').nth(2) {
                    Some("shift") => NSEventModifierFlags::Shift,
                    Some("control") => NSEventModifierFlags::Control,
                    Some("command") => NSEventModifierFlags::Command,
                    _ => NSEventModifierFlags::empty(),
                };
                if let Some(web) = self.page() {
                    let b = web.bounds().size;
                    let at = web.convertPoint_toView(NSPoint::new(b.width * n(3).unwrap_or(0.5), b.height * n(4).unwrap_or(0.5)), None);
                    let (dx, dy, window) = (n(1).unwrap_or(0.0), n(0).unwrap_or(0.0), dispatch2::MainThreadBound::new(self.w.window.clone(), self.mtm));
                    // Not from in here: real events find the app at rest.
                    dispatch2::DispatchQueue::main().exec_async(move || turn_wheel(window.get(MainThreadMarker::new().unwrap()), dx, dy, at, flags));
                }
                ok
            }
            "press" if self.test => {
                // press <x> <y> [cmd]: a click on the page, from its top
                // left corner. Handed to the web view, not to macOS.
                let mut parts = rest.split(' ');
                let mut number = || parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                let (x, y) = (number(), number());
                let flags = if parts.next() == Some("cmd") { NSEventModifierFlags::Command } else { NSEventModifierFlags::empty() };
                let Some(web) = self.page().cloned() else { return Some(ok) };
                let y = if web.isFlipped() { y } else { web.bounds().size.height - y };
                let at = web.convertPoint_toView(NSPoint::new(x, y), None);
                for (kind, pressure) in [(NSEventType::LeftMouseDown, 1.0), (NSEventType::LeftMouseUp, 0.0)] {
                    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                        kind, at, flags, objc2_foundation::NSProcessInfo::processInfo().systemUptime(), self.w.window.windowNumber(), None, 0, 1, pressure,
                    );
                    if let Some(event) = event {
                        if kind == NSEventType::LeftMouseDown { web.mouseDown(&event) } else { web.mouseUp(&event) }
                    }
                }
                ok
            }
            "hit" => {
                // Which view would a real click at (x, y from top-left) reach?
                let mut it = rest.split(' ').filter_map(|v| v.parse::<f64>().ok());
                let (x, y) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
                let h = self.w.window.frame().size.height;
                let top = unsafe { self.w.root.superview() };
                let hit = top.and_then(|t| t.hitTest(NSPoint::new(x, h - y)));
                match hit {
                    Some(v) => {
                        let role = v.downcast_ref::<DimView>().map(|d| format!("{:?} {}", d.role(), d.arg())).unwrap_or_default();
                        format!(r#"{{"ok":true,"class":{},"role":{}}}"#, json(&v.class().name().to_string_lossy()), json(&role))
                    }
                    None => r#"{"ok":true,"class":null}"#.into(),
                }
            }
            "hover" | "unhover" => {
                if rest == "reload" {
                    self.hover(Role::Reload, 0, verb == "hover");
                    return Some(ok);
                }
                let index: usize = rest.parse().unwrap_or(0);
                match self.w.tabs.get(index).map(|t| t.id) {
                    Some(id) => {
                        self.hover(Role::Tab, id, verb == "hover");
                        ok
                    }
                    None => r#"{"ok":false,"error":"no such tab"}"#.into(),
                }
            }
            "peek" | "unpeek" => {
                if verb == "peek" {
                    self.hover(Role::SideEdge, 0, true);
                } else {
                    self.hover(Role::SidePeek, 0, false);
                }
                ok
            }
            "drag-sidebar" => {
                let x: f64 = rest.parse().unwrap_or(280.0);
                self.handle(Event::Drag(x - 40.0, false));
                self.handle(Event::Drag(x, true));
                ok
            }
            "drag-split" => {
                self.handle(Event::SplitDrag(rest.parse().unwrap_or(0.0), true));
                ok
            }
            "title-double-click" => {
                self.handle(Event::TitleDoubleClick);
                ok
            }
            _ => return None,
        })
    }

    /// Windows, downloads and what the Mac does. (`None`: not one of these.)
    fn control_window(&mut self, verb: &str, rest: &str) -> Option<String> {
        let ok = OK.to_string();
        Some(match verb {
            "window" => {
                // window new | private | close | focus <number>
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, ""));
                match what {
                    "new" => self.new_window(false),
                    "private" => self.new_window(true),
                    // As a click on the red button does it, and as late.
                    "close" => {
                        let none: Option<&AnyObject> = None;
                        let _: () = unsafe { msg_send![&*self.w.window, performSelector: sel!(performClose:), withObject: none, afterDelay: 0.0f64] };
                    }
                    "focus" => {
                        if let Ok(n) = arg.parse::<isize>()
                            && self.focus(n) {
                                self.key = n;
                            }
                    }
                    _ => {}
                }
                ok
            }
            // Into full screen, or out of it.
            "fullscreen" if self.test => {
                let window = dispatch2::MainThreadBound::new(self.w.window.clone(), self.mtm);
                dispatch2::DispatchQueue::main().exec_async(move || window.get_on_main(|w| w.toggleFullScreen(None)));
                ok
            }
            // resize <width> <height>: as if its corner were dragged there.
            "resize" if self.test => {
                if let Some((w, h)) = rest.split_once(' ').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
                    let mut frame = self.w.window.frame();
                    frame.origin.y += frame.size.height - h;
                    frame.size = NSSize::new(w, h);
                    // (Later: resizing calls back into Dim.)
                    let window = dispatch2::MainThreadBound::new(self.w.window.clone(), self.mtm);
                    dispatch2::DispatchQueue::main().exec_async(move || {
                        window.get_on_main(|w| w.setFrame_display(frame, true));
                    });
                }
                ok
            }
            // mouse left|right <x> <y> | mouse drag <x> <y> <to x> <to y> | mouse escape: an event of Dim's own, by
            // the way a real one takes once it is here (the system never sees it)
            "mouse" if self.test => {
                let mut it = rest.split(' ');
                let what = it.next().unwrap_or("");
                let mut n = || it.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                let at = self.w.root.convertPoint_toView(NSPoint::new(n(), n()), None);
                let to = self.w.root.convertPoint_toView(NSPoint::new(n(), n()), None);
                let half = NSPoint::new((at.x + to.x) / 2.0, (at.y + to.y) / 2.0);
                let app = NSApplication::sharedApplication(self.mtm);
                let kinds = match what {
                    "left" => vec![(NSEventType::LeftMouseDown, at), (NSEventType::LeftMouseUp, at)],
                    "right" => vec![(NSEventType::RightMouseDown, at), (NSEventType::RightMouseUp, at)],
                    // (Without letting go, or letting go only.)
                    "hold" => vec![(NSEventType::LeftMouseDown, at), (NSEventType::LeftMouseDragged, half), (NSEventType::LeftMouseDragged, to)],
                    "move" => vec![(NSEventType::LeftMouseDragged, at)],
                    "drop" => vec![(NSEventType::LeftMouseUp, at)],
                    "drag" => vec![(NSEventType::LeftMouseDown, at), (NSEventType::LeftMouseDragged, half), (NSEventType::LeftMouseDragged, to), (NSEventType::LeftMouseUp, to)],
                    _ => vec![],
                };
                for (kind, at) in kinds {
                    let ev = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(kind, at, NSEventModifierFlags::empty(), 0.0, self.w.id, None, 0, 1, 1.0);
                    if let Some(ev) = ev {
                        app.postEvent_atStart(&ev, false);
                    }
                }
                if what == "escape" {
                    let esc = ns_string!("\u{1b}");
                    let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), 0.0, self.w.id, None, esc, esc, false, 53);
                    if let Some(ev) = ev {
                        app.postEvent_atStart(&ev, false);
                    }
                }
                ok
            }
            // Where the open one is.
            "drawer" => format!(r#"{{"ok":true,"frame":{}}}"#, serde_json::to_string(&self.drawer_frame()).unwrap_or_else(|_| "null".into())),
            "downloads" => {
                // downloads toggle | downloads act <row> | downloads clear
                let (what, arg) = rest.split_once(' ').unwrap_or((rest, "0"));
                match what {
                    "toggle" => self.toggle_downloads(),
                    "act" => self.download_action(arg.parse().unwrap_or(0)),
                    "clear" => self.click(Role::DownloadsClear, 0),
                    _ => {}
                }
                ok
            }
            "cancel-download" => {
                if let Some(key) = self.running().first().copied() {
                    self.cancel_download(key);
                }
                ok
            }
            // quit-answer <keep|quit>: what to say about running downloads.
            "quit-answer" => {
                self.quit_answer = rest != "keep";
                ok
            }
            "wake" => {
                self.handle(Event::Woke);
                ok
            }
            "probe-update" => {
                if let Some(u) = &self.updater { u.probe() }
                ok
            }
            // How bright what lies behind the page (and its scroll bar) is.
            "under-page" => {
                let color = self.page().and_then(|web| unsafe { web.underPageBackgroundColor() }.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()));
                format!(r#"{{"ok":true,"value":{:.1}}}"#, color.map_or(-1.0, |c| c.brightnessComponent()))
            }
            // What is on its way: whether a page is waited for, over the one
            // before; how many pages of a split are still there under it; how much of it is seen; the color a page left in its
            // card; how far aside the sidebar is, and if the ink's edge moves.
            "moving" => {
                let seen = |v: &NSView, path: &str| v.layer().and_then(|l| unsafe { l.presentationLayer() }).and_then(|l| l.valueForKeyPath(&ns(path))).and_then(|v| v.downcast::<NSNumber>().ok()).map_or(0.0, |n| n.as_f64());
                let moves = |l: Option<Retained<objc2_quartz_core::CALayer>>, key: &str| l.is_some_and(|l| unsafe { l.animationForKey(&ns(key)) }.is_some());
                format!(
                    r#"{{"ok":true,"waiting":{},"under":{},"left":{},"page":{:.2},"card":{:.2},"fill":{},"side":{:.1},"names":{},"edge":{},"deep":{},"blank":{},"flies":{:.1},"old":{},"held":{}}}"#,
                    self.w.awaited.is_some(),
                    self.w.under.is_some(),
                    self.w.leaving.iter().filter(|v| !v.subviews().is_empty()).count(),
                    self.page().map_or(-1.0, |web| seen(web, "opacity")),
                    seen(&self.w.content, "opacity"),
                    moves(self.w.content.layer(), "dim-fill"),
                    seen(&self.w.sidebar, "transform.translation.x"),
                    self.w.tabs.iter().any(|t| t.view.title.visibleRect().size.width > 0.0),
                    self.w.ink.edge_moves(),
                    self.w.deep.len(),
                    moves(self.page().and_then(|web| steady::host(web)), "dim-blank"),
                    // How far a tab, or the icon in it, is from its place.
                    self.w.tabs.iter().filter(|t| !t.view.pill.isHidden()).flat_map(|t| [t.view.pill.layer(), t.view.icon.layer()]).filter_map(|layer| {
                        let layer = layer?;
                        let (now, then) = (unsafe { layer.presentationLayer() }?.position(), layer.position());
                        Some((now.x - then.x).abs() + (now.y - then.y).abs())
                    }).fold(0.0, f64::max),
                    self.w.changed.is_some(),
                    steady::holds(),
                )
            }
            "display-rate" => format!(r#"{{"ok":true,"value":{}}}"#, self.w.window.screen().map(|s| s.maximumFramesPerSecond()).unwrap_or(60)),
            _ => return None,
        })
    }

    /// The Settings window. (`None`: not one of these.)
    fn control_settings(&mut self, verb: &str, rest: &str) -> Option<String> {
        let ok = OK.to_string();
        Some(match verb {
            "settings" => {
                // settings open | close | set <tabs|sidebar|search|custom|block|updates> <value>
                let mut parts = rest.splitn(3, ' ');
                let (what, name, value) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                match what {
                    "open" => self.run(Command::OpenSettings),
                    "forget" => self.setting_changed(settings::FORGET + name.parse::<isize>().unwrap_or(0)),
                    "pane" => {
                        if let Some(ui) = &self.settings {
                            ui.show_pane(name.parse().unwrap_or(0));
                        }
                    }
                    "ext-toggle" => self.setting_changed(settings::EXT_TOGGLE + name.parse::<isize>().unwrap_or(0)),
                    "close" => {
                        if let Some(ui) = &self.settings {
                            ui.window.close();
                        }
                    }
                    "set" => {
                        let Some(ui) = &self.settings else {
                            return Some(r#"{"ok":false,"error":"settings are not open"}"#.into());
                        };
                        let state = if value == "on" { NSControlStateValueOn } else { NSControlStateValueOff };
                        let tag = match name {
                            "tabs" => {
                                ui.tabs.setSelectedSegment(if value == "sidebar" { 1 } else { 0 });
                                settings::TABS
                            }
                            "sidebar" => {
                                ui.sidebar.setState(state);
                                settings::SIDEBAR
                            }
                            "search" => {
                                ui.search.selectItemAtIndex(value.parse().unwrap_or(0));
                                settings::SEARCH
                            }
                            "custom" => {
                                ui.search.selectItemAtIndex(settings::ENGINES.len() as isize);
                                ui.custom.setStringValue(&ns(value));
                                settings::CUSTOM
                            }
                            "block" => {
                                ui.block.setState(state);
                                settings::BLOCK
                            }
                            "motion" => {
                                ui.motion.setState(state);
                                settings::MOTION
                            }
                            "updates" => {
                                ui.updates.setState(state);
                                settings::UPDATES
                            }
                            _ => 0,
                        };
                        self.setting_changed(tag);
                    }
                    _ => {}
                }
                ok
            }
            _ => return None,
        })
    }

    pub(super) fn state_json(&self) -> String {
        let tabs: Vec<String> = self
            .w
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let f = t.view.pill.frame();
                // (In the window, for `mouse`: where to take hold of it.)
                let at = self.w.root.convertPoint_fromView(NSPoint::new(40.0, 12.0), Some(&t.view.pill));
                format!(
                    r#"{{"id":{},"title":{},"url":{},"active":{},"loading":{},"sleeping":{},"space":{},"folder":{},"shown":{},"blocked":{},"icon":{},"sound":{},"process":{},"x":{},"y":{},"w":{},"at":"{:.0} {:.0}","close_visible":{}}}"#,
                    t.id,
                    json(&t.title),
                    json(&t.url),
                    i == self.w.active,
                    t.loading,
                    t.pending.is_some(),
                    t.space,
                    t.folder.map(|f| f.to_string()).unwrap_or_else(|| "null".into()),
                    !t.view.pill.isHidden(),
                    t.blocked,
                    self.icons.contains_key(&t.icon_url),
                    match t.sound() { Sound::None => "null", Sound::On => r#""on""#, Sound::Muted => r#""muted""# },
                    // The process drawing the page, for tests of crashes.
                    t.web.as_ref().map_or(0, |web| -> i32 { unsafe { msg_send![&**web, _webProcessIdentifier] } }),
                    f.origin.x,
                    f.origin.y,
                    f.size.width,
                    at.x,
                    at.y,
                    !t.view.close.isHidden()
                )
            })
            .collect();
        let items: Vec<String> = self.w.palette.items.iter().map(|i| format!(r#"{{"title":{},"detail":{}}}"#, json(&i.title), json(&i.detail))).collect();
        let f = self.w.window.frame();
        // screencapture wants a top-left origin on the main display.
        let screen_h = NSScreen::screens(self.mtm).firstObject().map(|s| s.frame().size.height).unwrap_or(0.0);
        format!(
            r#"{{"ok":true,"engine":"webkit","tabs":[{}],"palette":{{"open":{},"find":{},"mode":"{:?}","text":{},"selected":{},"items":[{}]}},"status":{{"address":{},"not_secure":{},"info":{},"cut":{}}},"dialog":{},"updater":{},"update":{},"extensions":{},"ext_items":{},"blocker":{{"on":{},"full_lists":{},"building":{}}},"space_panel":{},"dragging":{},"naming":{},"folders":{},"spaces":{{"active":{},"drop":{},"names":{},"chips":{},"list":{}}},"layout":{{"vertical":{},"sidebar":{},"floating":{},"content_x":{},"content_w":{},"split":{},"clear":{:?},"drop_side":{}}},"downloading":{},"downloads":{},"permissions":{},"app_menu":{},"settings":{{"open":{},"number":{},"pane":{},"panes":{},"extensions":{}}},"config":{},"ext_menu":{},"ext_panel":{{"open":{},"rows":{}}},"dl":{{"button":{},"open":{},"empty":{},"scroll":[{},{}],"rows":{}}},"windows":{{"count":{},"private":{},"numbers":{}}},"window":{{"title":{},"number":{},"bounds":{{"x":{},"y":{},"width":{},"height":{}}}}}}}"#,
            tabs.join(","),
            self.w.palette.open,
            json(&self.w.palette.count.stringValue().to_string()),
            self.w.palette.mode,
            json(&self.palette_text()),
            self.w.palette.selected,
            items.join(","),
            json(&self.w.address_text.stringValue().to_string()),
            self.w.tabs.get(self.w.active).is_some_and(|t| t.warns()),
            json(&self.w.info.stringValue().to_string()),
            self.w.info.fittingSize().width > self.w.info.frame().size.width + 0.5,
            crate::dialogs::shown(&self.w.window).map_or("null".into(), |(title, text, buttons, mute)| {
                serde_json::json!({"title": title, "text": text, "buttons": buttons, "mute": mute}).to_string()
            }),
            self.updater.is_some(),
            json(self.update.as_deref().unwrap_or("")),
            serde_json::to_string(&self.extensions.iter().map(|e| e.0.clone()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.ext_items).unwrap_or_else(|_| "[]".into()),
            self.config.block_trackers,
            self.full.len(),
            self.full_building,
            serde_json::to_string(&self.space_panel_said()).unwrap_or_else(|_| "null".into()),
            self.w.held.is_some(),
            self.w.naming.as_ref().map_or("null".into(), |n| format!(r#"{{"id":{},"space":{},"text":{},"focused":{}}}"#, if let Named::Folder(id) = n.0 { id as i64 } else { -1 }, if let Named::Space(i) = n.0 { i as i64 } else { -1 }, json(&n.1.stringValue().to_string()), n.1.currentEditor().is_some())),
            serde_json::to_string(&self.w.folders).unwrap_or_else(|_| "[]".into()),
            self.w.space,
            self.w.drop_space.map(|d| d as i64).unwrap_or(-1),
            self.w.space_chips.first().map(|c| !c.name.isHidden()).unwrap_or(false),
            {
                // Centre of each space's chip in window coordinates (from the top-left).
                let centres: Vec<(f64, f64)> = self.w.space_chips.iter().map(|c| {
                    let f = c.chip.frame();
                    let p = self.w.root.convertPoint_fromView(NSPoint::new(f.origin.x + f.size.width / 2.0, f.origin.y + f.size.height / 2.0), Some(&self.w.spacebar));
                    (p.x.round(), p.y.round())
                }).collect();
                serde_json::to_string(&centres).unwrap_or_else(|_| "[]".into())
            },
            serde_json::to_string(&self.w.spaces).unwrap_or_else(|_| "[]".into()),
            self.config.vertical_tabs,
            !self.w.sidebar.isHidden(),
            !self.w.side_peek.isHidden(),
            self.w.content.frame().origin.x,
            self.w.content.frame().size.width,
            // The two tabs side by side, and how wide each is.
            match self.on_screen()[..] {
                [l, r] => format!("[{l},{r},{},{}]", self.w.content.frame().size.width, self.w.aside.frame().size.width),
                _ => "null".into(),
            },
            // Which of the two show the ink behind them.
            self.w.clear,
            match self.w.drop_side { None => "null", Some(true) => r#""right""#, Some(false) => r#""left""# },
            serde_json::to_string(&self.running().iter().map(|k| &self.downloading[k]).map(|d| (d.name.clone(), d.progress())).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(self.past_downloads().1).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&perms::list()).unwrap_or_else(|_| "[]".into()),
            {
                // Titles in the app ("Dim") menu, with their shortcut key.
                let app = NSApplication::sharedApplication(self.mtm);
                let items = app.mainMenu().and_then(|m| m.itemAtIndex(0)).and_then(|i| i.submenu()).map(|m| m.itemArray().iter().filter(|i| !i.isSeparatorItem()).map(|i| format!("{}{}", i.title(), if i.keyEquivalent().length() > 0 { format!(" ⌘{}", i.keyEquivalent()) } else { String::new() })).collect::<Vec<_>>()).unwrap_or_default();
                serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
            },
            self.settings.as_ref().map(|ui| ui.window.isVisible()).unwrap_or(false),
            self.settings.as_ref().map(|ui| ui.window.windowNumber()).unwrap_or(0),
            self.settings.as_ref().map(|ui| ui.pane()).unwrap_or(0),
            serde_json::to_string(&settings::PANES.iter().map(|p| p.0).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.settings.as_ref().map(|ui| ui.extension_texts()).unwrap_or_default()).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&self.config).unwrap_or_else(|_| "{}".into()),
            serde_json::to_string(&self.ext_menu.itemArray().iter().map(|i| i.title().to_string()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            self.w.drawer.is(Panel::Extensions),
            serde_json::to_string(&*self.w.ext_panel.said.borrow()).unwrap_or_else(|_| "[]".into()),
            !self.w.dl.button.isHidden(),
            self.w.drawer.is(Panel::Downloads),
            json(&if self.w.dl.empty.isHidden() { String::new() } else { self.w.dl.empty.stringValue().to_string() }),
            self.w.dl.list.frame().size.height,
            self.w.dl.scroll.frame().size.height,
            serde_json::to_string(&self.w.dl.shown.iter().enumerate().map(|(i, r)| {
                let kind = match r { DownloadRow::Active(_) => "active", DownloadRow::Stopped(_) => "stopped", DownloadRow::Done(_) => "done" };
                let v = &self.w.dl.rows[i];
                (kind.to_string(), v.name.stringValue().to_string(), v.detail.stringValue().to_string())
            }).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            1 + self.others.len(),
            self.w.private,
            serde_json::to_string(&std::iter::once(&self.w).chain(self.others.iter()).map(|w| w.id).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
            json(self.w.tabs.get(self.w.active).map(|t| t.title.as_str()).unwrap_or("")),
            self.w.window.windowNumber(),
            f.origin.x as i64,
            (screen_h - f.origin.y - f.size.height) as i64,
            f.size.width as i64,
            f.size.height as i64
        )
    }
}
