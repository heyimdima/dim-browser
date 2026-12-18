//! Command execution and page lifecycle hooks.

use super::{Dim, cs};
use crate::{commands::Command, omnibox};
use cef::*;

impl Dim {
    pub(super) fn run(&mut self, cmd: Command) {
        if self.quitting {
            return;
        }
        let browser = self.active_browser();
        let host = self.active_host();
        match cmd {
            Command::Palette(mode) => self.open_palette(mode),
            Command::CloseTab => {
                if let Some(id) = self.active {
                    self.close_tab(id);
                }
            }
            Command::ReopenClosedTab => {
                if let Some(url) = self.recently_closed.pop() {
                    self.open_tab(url, true);
                }
            }
            Command::DuplicateTab => {
                if let Some(url) = self.active_tab().map(|t| t.url.clone()) {
                    self.open_tab(url, true);
                }
            }
            Command::MoveTabLeft | Command::MoveTabRight => {
                if let Some(i) = self.active.and_then(|a| self.index_of(a)) {
                    let j = if cmd == Command::MoveTabLeft { i.checked_sub(1) } else { Some(i + 1) };
                    if let Some(j) = j.filter(|&j| j < self.tabs.len()) {
                        self.tabs.swap(i, j);
                        if let Some(strip) = self.strip() {
                            strip.reorder_child_view(Some(&mut View::from(&self.tabs[j].panel)), j as i32);
                        }
                        self.session_dirty = true;
                        self.relayout();
                        self.refresh_all_tabs();
                    }
                }
            }
            Command::CloseOtherTabs | Command::CloseTabsToRight => {
                if let Some(i) = self.active.and_then(|a| self.index_of(a)) {
                    let doomed: Vec<u32> = self
                        .tabs
                        .iter()
                        .enumerate()
                        .filter(|(k, _)| if cmd == Command::CloseOtherTabs { *k != i } else { *k > i })
                        .map(|(_, t)| t.id)
                        .collect();
                    for id in doomed {
                        self.close_tab(id);
                    }
                }
            }
            Command::SleepOtherTabs => {
                let before = self.tabs.iter().filter(|t| t.view.is_some()).count();
                self.sleep_idle_tabs(std::time::Duration::ZERO, false);
                let after = self.tabs.iter().filter(|t| t.view.is_some()).count();
                self.set_notice(format!("slept {} tab{}", before - after, if before - after == 1 { "" } else { "s" }));
            }
            Command::ToggleVerticalTabs => self.toggle_vertical_tabs(),
            Command::ToggleSidebar => self.toggle_sidebar(),
            Command::NextTab | Command::PrevTab => {
                let n = self.tabs.len();
                if let Some(i) = self.active.and_then(|a| self.index_of(a)).filter(|_| n > 1) {
                    let j = if cmd == Command::NextTab { (i + 1) % n } else { (i + n - 1) % n };
                    self.activate(self.tabs[j].id);
                }
            }
            Command::SelectTab(i) => {
                if let Some(id) = self.tabs.get(i).map(|t| t.id) {
                    self.activate(id);
                }
            }
            Command::SelectLastTab => {
                if let Some(id) = self.tabs.last().map(|t| t.id) {
                    self.activate(id);
                }
            }
            Command::Reload | Command::HardReload => {
                if let Some(t) = self.active.and_then(|a| self.tab_mut(a)) {
                    t.load_error = None;
                }
                if cmd == Command::Reload {
                    browser.iter().for_each(|b| b.reload());
                } else {
                    browser.iter().for_each(|b| b.reload_ignore_cache());
                }
            }
            Command::Stop => browser.iter().for_each(|b| b.stop_load()),
            Command::Back => browser.iter().for_each(|b| b.go_back()),
            Command::Forward => browser.iter().for_each(|b| b.go_forward()),
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
                if let Some(h) = host {
                    let level = match cmd {
                        Command::ZoomIn => (h.zoom_level() + 0.5).min(5.0),
                        Command::ZoomOut => (h.zoom_level() - 0.5).max(-5.0),
                        _ => 0.0,
                    };
                    h.set_zoom_level(level);
                }
                self.refresh_status();
            }
            Command::ToggleBookmark => {
                let page = self.active_tab().filter(|t| t.url.starts_with("http")).map(|t| (t.url.clone(), t.display_title()));
                match page {
                    Some((url, title)) => {
                        let on = self.bookmarks.toggle(&url, &title);
                        self.set_notice(if on { "bookmarked ★" } else { "bookmark removed" });
                    }
                    None => self.set_notice("only web pages can be bookmarked"),
                }
            }
            Command::ShowDownloads => {
                let dir = crate::handlers::download_dir();
                open_with_system(&[&dir.to_string_lossy()]);
            }
            Command::ClearHistory => {
                self.history.clear();
                self.recently_closed.clear();
                self.set_notice("browsing history cleared");
            }
            Command::CheckForUpdates => {
                if self.update.is_some() {
                    // Already known: go get it.
                    self.open_tab(crate::update::RELEASES_PAGE.to_string(), true);
                } else {
                    self.set_notice("checking for updates…");
                    crate::update::check(true);
                }
            }
            Command::OpenSettings => {
                // Make sure the file exists with every key, then open it in
                // the default text editor.
                self.config.save(&self.data_dir);
                let path = crate::store::Config::path(&self.data_dir);
                open_with_system(&["-t", &path.to_string_lossy()]);
                self.set_notice("settings apply after restarting Dim");
            }
            Command::DevTools => self.toggle_devtools(),
            Command::Print => {
                if let Some(h) = host {
                    h.print();
                }
            }
            Command::ViewSource => {
                if let Some(url) = self.active_tab().map(|t| t.url.clone()) {
                    if url.starts_with("http") || url.starts_with("file:") {
                        self.open_tab(format!("view-source:{url}"), true);
                    }
                }
            }
            Command::CopyUrl | Command::CopyMarkdownLink => {
                if let Some(t) = self.active_tab() {
                    let text = if cmd == Command::CopyUrl {
                        t.url.clone()
                    } else {
                        format!("[{}]({})", t.display_title().replace(['[', ']'], ""), t.url)
                    };
                    #[cfg(target_os = "macos")]
                    crate::mac::set_clipboard(&text);
                    self.set_notice(format!("copied {}", if cmd == Command::CopyUrl { "url" } else { "markdown link" }));
                }
            }
            Command::ClearSiteData => {
                let origin = self.active_tab().and_then(|t| origin_of(&t.url));
                if let (Some(h), Some(origin)) = (host, origin) {
                    devtools_method(&h, "Storage.clearDataForOrigin", &[("origin", Value::Str(&origin)), ("storageTypes", Value::Str("all"))]);
                    devtools_method(&h, "Network.clearBrowserCache", &[]);
                    self.set_notice(format!("cleared site data for {}", omnibox::display_url(&origin)));
                    browser.iter().for_each(|b| b.reload_ignore_cache());
                }
            }
            Command::ToggleCache => {
                if let (Some(h), Some(id)) = (host, self.active) {
                    let off = self.tab(id).is_some_and(|t| !t.cache_disabled);
                    devtools_method(&h, "Network.enable", &[]);
                    devtools_method(&h, "Network.setCacheDisabled", &[("cacheDisabled", Value::Bool(off))]);
                    if let Some(t) = self.tab_mut(id) {
                        t.cache_disabled = off;
                    }
                    self.set_notice(if off { "http cache disabled for this tab" } else { "http cache enabled" });
                }
            }
            Command::Quit => self.quit(),
        }
    }

    pub(super) fn on_load_end(&mut self, browser: i32) {
        let Some(t) = self.tab_by_browser(browser) else { return };
        let (id, url, title) = (t.id, t.url.clone(), t.title.clone());
        if let Some((code, text, failed)) = t.load_error.clone() {
            // Paint Dim's error page into Chromium's (empty) error document;
            // loading a data: URL instead would add a history entry.
            if let Some(frame) = t.browser.as_ref().and_then(|b| b.main_frame()) {
                frame.execute_java_script(Some(&cs(&error_page_js(code, &text, &failed))), None, 0);
            }
        } else {
            self.history.record(&url, &title);
        }
        self.refresh_tab(id);
    }
}

pub(super) fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    Some(format!("{scheme}://{host}"))
}

enum Value<'a> {
    Str(&'a str),
    Bool(bool),
}

/// Fire-and-forget Chrome DevTools Protocol call on a tab.
fn devtools_method(host: &BrowserHost, method: &str, params: &[(&str, Value)]) {
    let mut dict = dictionary_value_create();
    if let Some(d) = &dict {
        for (k, v) in params {
            match v {
                Value::Str(s) => d.set_string(Some(&cs(k)), Some(&cs(s))),
                Value::Bool(b) => d.set_bool(Some(&cs(k)), *b as i32),
            };
        }
    }
    host.execute_dev_tools_method(0, Some(&cs(method)), dict.as_mut());
}

fn js_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn error_page_js(code: i32, text: &str, url: &str) -> String {
    let host = omnibox::display_url(url);
    format!(
        r#"(function(){{
if (document.body && document.body.dataset.dimError) return;
document.documentElement.innerHTML = `<head><meta charset="utf-8"><style>
:root{{color-scheme:dark}}html,body{{margin:0;height:100%;background:#0D0F12;color:#D7DCE3;font:13px/1.6 Menlo,ui-monospace,monospace}}
main{{height:100%;display:flex;flex-direction:column;justify-content:center;padding:0 12vw;gap:10px}}
h1{{margin:0;font-size:15px;font-weight:600;color:#E5C07B}}p{{margin:0;color:#8A93A3}}code{{color:#D7DCE3}}
</style></head><body data-dim-error="1"><main><h1></h1><p id=u></p><p id=e></p><p style="font:13px -apple-system,BlinkMacSystemFont,sans-serif">⌘R retry · ⌘L edit address · ⌘[ back</p></main></body>`;
document.title = {host};
document.querySelector('h1').textContent = "can't reach " + {host};
document.getElementById('u').textContent = {url};
document.getElementById('e').textContent = {text} + " (" + {code} + ")";
}})();"#,
        host = js_string(&host),
        url = js_string(url),
        text = js_string(text),
        code = code,
    )
}

/// Hand something to macOS `open` (reveal a file, open a folder or editor).
pub(super) fn open_with_system(args: &[&str]) {
    let _ = std::process::Command::new("open").args(args).spawn();
}

/// "840 ms", "1.24 s"
pub(super) fn human_ms(ms: u64) -> String {
    if ms < 1000 { format!("{ms} ms") } else { format!("{:.2} s", ms as f64 / 1e3) }
}

/// Terminal-style progress bar: "████░░░░░░ 42%".
pub(super) fn progress_bar(progress: f64) -> String {
    let p = progress.clamp(0.0, 1.0);
    let filled = (p * 10.0).round() as usize;
    format!("{}{} {:>3.0}%", "█".repeat(filled), "░".repeat(10 - filled), p * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readouts() {
        assert_eq!(human_ms(840), "840 ms");
        assert_eq!(human_ms(1240), "1.24 s");
        assert_eq!(progress_bar(0.42), "████░░░░░░  42%");
    }

    #[test]
    fn origins() {
        assert_eq!(origin_of("https://a.com/x?y"), Some("https://a.com".into()));
        assert_eq!(origin_of("http://localhost:3000/"), Some("http://localhost:3000".into()));
        assert_eq!(origin_of("data:text/html,x"), None);
    }
}
