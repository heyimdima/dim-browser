//! Questions in a sheet on the window of the page that asks: alert(),
//! confirm(), prompt() and leaving a page with unsaved changes.
//!
//! Held outside the app state because WebKit asks from callbacks, and
//! because it must get its answer even when the tab goes away first.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Dialogs further apart than this do not count as one after another.
const PAUSE: Duration = Duration::from_secs(10);
/// Longer texts would push the buttons off the screen.
const MAX_CHARS: usize = 1200;
const MAX_LINES: usize = 20;

pub struct Question {
    /// Who asks, in bold.
    pub title: String,
    pub text: String,
    /// The first is the answer to Return, the last one to Escape.
    pub buttons: &'static [&'static str],
    /// A field to type in, and what it starts with.
    pub field: Option<String>,
    /// Offer to stop this page's dialogs.
    pub mute: bool,
}

/// What was answered. A tab that closed, and a page that is no longer
/// allowed to ask, get the last button.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub button: usize,
    pub text: String,
}

struct Open {
    id: u64,
    web: usize,
    window: Retained<NSWindow>,
    alert: Retained<NSAlert>,
    field: Option<Retained<NSTextField>>,
    last: usize,
    done: Box<dyn FnOnce(Answer)>,
}

/// How often a page has asked lately.
#[derive(Default)]
struct Asker {
    count: usize,
    at: Option<Instant>,
    /// The user has had enough of this site's dialogs.
    muted: Option<String>,
}

thread_local! {
    static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
    static ASKERS: RefCell<HashMap<usize, Asker>> = RefCell::new(HashMap::new());
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

/// A page (its web view) wants to ask something. `None`: not any more.
/// Otherwise whether to offer to stop it, from the second in a row on.
pub fn turn(web: usize) -> Option<bool> {
    ASKERS.with_borrow_mut(|a| a.entry(web).or_default().turn(Instant::now()))
}

impl Asker {
    fn turn(&mut self, now: Instant) -> Option<bool> {
        if self.muted.is_some() {
            return None;
        }
        if self.at.is_none_or(|t| now - t > PAUSE) {
            self.count = 0;
        }
        self.count += 1;
        self.at = Some(now);
        Some(self.count > 1)
    }

    fn moved(&mut self, host: Option<&str>) {
        // Loading itself again does not give a site its dialogs back.
        if host.is_none() || self.muted.as_deref() != host {
            self.muted = None;
        }
    }
}

/// The page went to a site by itself, or (`None`) where the user sent it.
pub fn unmute(web: usize, host: Option<&str>) {
    ASKERS.with_borrow_mut(|a| if let Some(a) = a.get_mut(&web) { a.moved(host) });
}

/// Cut a page's text to what fits in a dialog.
fn fit(text: &str) -> String {
    let lines: Vec<&str> = text.lines().take(MAX_LINES + 1).collect();
    let more = lines.len() > MAX_LINES;
    let mut out = crate::palette::truncate(&lines[..lines.len().min(MAX_LINES)].join("\n"), MAX_CHARS);
    if more && !out.ends_with('…') {
        out.push_str("\n…");
    }
    out
}

/// Ask in a sheet on `window`. `host` is the site, for muting it.
pub fn ask(mtm: MainThreadMarker, web: usize, host: &str, window: Option<Retained<NSWindow>>, q: Question, done: impl FnOnce(Answer) + 'static) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&q.title));
    alert.setInformativeText(&NSString::from_str(&fit(&q.text)));
    for b in q.buttons {
        alert.addButtonWithTitle(&NSString::from_str(b));
    }
    if q.mute {
        alert.setShowsSuppressionButton(true);
        if let Some(b) = alert.suppressionButton() {
            b.setTitle(ns_string!("Don’t show more of these from this page"));
        }
    }
    let field = q.field.map(|text| {
        let field = NSTextField::textFieldWithString(&NSString::from_str(&text), mtm);
        field.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0)));
        alert.setAccessoryView(Some(&field));
        alert.window().setInitialFirstResponder(Some(&field));
        field
    });
    // A page's question must not keep Dim from quitting.
    alert.window().setPreventsApplicationTerminationWhenModal(false);
    let id = NEXT.replace(NEXT.get() + 1);
    let last = q.buttons.len() - 1;
    let host = host.to_string();
    let answered = move |response: NSModalResponse| {
        let Some(open) = take(|o| o.id == id) else { return };
        let button = usize::try_from(response - NSAlertFirstButtonReturn).unwrap_or(open.last).min(open.last);
        ASKERS.with_borrow_mut(|a| {
            let asker = a.entry(open.web).or_default();
            asker.at = Some(Instant::now());
            if open.alert.suppressionButton().is_some_and(|b| b.state() == NSControlStateValueOn) {
                asker.muted = Some(host.clone());
            }
        });
        let text = open.field.as_ref().map(|f| f.stringValue().to_string()).unwrap_or_default();
        (open.done)(Answer { button, text });
    };
    let Some(window) = window else {
        // Not in a window: nothing to attach it to.
        let window = alert.window();
        OPEN.with_borrow_mut(|o| o.push(Open { id, web, window, alert: alert.clone(), field, last, done: Box::new(done) }));
        return answered(alert.runModal());
    };
    OPEN.with_borrow_mut(|o| o.push(Open { id, web, window: window.clone(), alert: alert.clone(), field, last, done: Box::new(done) }));
    let block = RcBlock::new(answered);
    alert.beginSheetModalForWindow_completionHandler(&window, Some(&block));
}

fn take(found: impl Fn(&Open) -> bool) -> Option<Open> {
    OPEN.with_borrow_mut(|o| o.iter().position(found).map(|i| o.remove(i)))
}

/// The page is gone: answer for it, and put its dialogs away.
pub fn dismiss(web: usize) {
    while let Some(open) = take(|o| o.web == web) {
        let sheet = open.alert.window();
        if open.window.attachedSheet().is_some_and(|s| s == sheet) {
            open.window.endSheet(&sheet);
        }
        (open.done)(Answer { button: open.last, text: String::new() });
    }
}

/// The tab has closed.
pub fn forget(web: usize) {
    dismiss(web);
    ASKERS.with_borrow_mut(|a| a.remove(&web));
}

/// What the sheet on a window says, for tests: title, text, buttons, and
/// whether the page can be stopped.
pub fn shown(window: &NSWindow) -> Option<(String, String, Vec<String>, bool)> {
    OPEN.with_borrow(|o| {
        let open = o.iter().find(|o| *o.window == *window)?;
        let buttons = open.alert.buttons().iter().map(|b| b.title().to_string()).collect();
        Some((open.alert.messageText().to_string(), open.alert.informativeText().to_string(), buttons, open.alert.showsSuppressionButton()))
    })
}

/// Press a button of that sheet as a click would, after ticking the box
/// (`mute`) or typing `text`. For tests.
pub fn press(window: &NSWindow, button: usize, mute: bool, text: Option<&str>) -> bool {
    let found = OPEN.with_borrow(|o| o.iter().find(|o| *o.window == *window).map(|o| (o.alert.clone(), o.field.clone())));
    let Some((alert, field)) = found else { return false };
    if let (Some(field), Some(text)) = (field, text) {
        field.setStringValue(&NSString::from_str(text));
    }
    if let (true, Some(b)) = (mute, alert.suppressionButton()) {
        b.setState(NSControlStateValueOn);
    }
    if let Some(b) = alert.buttons().iter().nth(button) {
        unsafe { b.performClick(None) };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_can_be_stopped_from_its_second_dialog_on() {
        let (mut a, t) = (Asker::default(), Instant::now());
        assert_eq!(a.turn(t), Some(false));
        assert_eq!(a.turn(t + Duration::from_secs(1)), Some(true));
        assert_eq!(a.turn(t + Duration::from_secs(60)), Some(false));
        a.muted = Some("a.example".into());
        assert_eq!(a.turn(t + Duration::from_secs(61)), None);
        a.moved(Some("a.example"));
        assert_eq!(a.turn(t + Duration::from_secs(62)), None);
        a.moved(Some("b.example"));
        assert_eq!(a.turn(t + Duration::from_secs(63)), Some(true));
        a.muted = Some("b.example".into());
        a.moved(None);
        assert!(a.turn(t + Duration::from_secs(64)).is_some());
    }

    #[test]
    fn long_texts_are_cut() {
        assert_eq!(fit("one\ntwo"), "one\ntwo");
        assert_eq!(fit(&"x\n".repeat(500)).lines().count(), MAX_LINES + 1);
        assert_eq!(fit(&"x".repeat(9000)).chars().count(), MAX_CHARS);
    }
}
