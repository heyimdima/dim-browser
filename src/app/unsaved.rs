//! Pages with something in them that is not saved: asked about before a tab, a
//! window or Dim closes on them, as WebKit asks before a page is left.

use super::*;
use std::rc::Rc;

/// What is about to be closed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Leaving {
    /// By tab id: closed, taken out of its folder too, or put to sleep.
    Tab(u32),
    Remove(u32),
    Sleep(u32),
    Window(isize),
    Quit,
}

/// How long pages have to say so. One that hangs must not keep its tab open.
const PATIENCE: f64 = 0.5;

/// What the page would answer if it were left now. (`beforeunload` is the only
/// way it has to say so, and asking leaves nothing.)
const ASK: &str = "(()=>{const e=document.createEvent('BeforeUnloadEvent');e.initEvent('beforeunload',false,true);dispatchEvent(e);return e.defaultPrevented||!!e.returnValue})()";

/// Answers as they come in.
struct Answers {
    left: Cell<usize>,
    unsaved: RefCell<Vec<u32>>,
}

impl App {
    /// Before closing something: ask its pages, those the user did anything
    /// in, whether that would lose something. False if there is none to ask.
    /// Else it is closed once they have answered.
    pub(super) fn ask_first(&mut self, what: Leaving) -> bool {
        if what == Leaving::Quit && std::mem::take(&mut self.may_quit) {
            return false;
        }
        let concerns = |w: &Win, t: &Tab| match what {
            Leaving::Tab(id) | Leaving::Remove(id) | Leaving::Sleep(id) => t.id == id,
            Leaving::Window(n) => w.id == n,
            Leaving::Quit => true,
        };
        let windows = std::iter::once(&self.w).chain(&self.others);
        let pages: Vec<_> = windows.flat_map(|w| w.tabs.iter().map(move |t| (w, t))).filter(|(w, t)| concerns(w, t) && t.nav.touched).filter_map(|(_, t)| Some((t.id, t.web.clone()?))).collect();
        if pages.is_empty() {
            return false;
        }
        let answers = Rc::new(Answers { left: Cell::new(pages.len()), unsaved: RefCell::default() });
        let done = move |a: &Answers| dispatch(Event::Unsaved(what, a.unsaved.take()));
        for (id, web) in pages {
            let a = answers.clone();
            let block = RcBlock::new(move |value: *mut AnyObject, _err: *mut NSError| {
                if a.left.get() == 0 {
                    return; // Too late.
                }
                if unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSNumber>()).is_some_and(|n| n.boolValue()) {
                    a.unsaved.borrow_mut().push(id);
                }
                a.left.set(a.left.get() - 1);
                if a.left.get() == 0 {
                    done(&a);
                }
            });
            unsafe { web.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&ns(ASK), None, &glide::world(self.mtm), Some(&block)) };
        }
        after(PATIENCE, move || {
            if answers.left.replace(0) > 0 {
                done(&answers);
            }
        });
        true
    }

    /// The pages have answered: these tabs have something unsaved.
    pub(super) fn unsaved(&mut self, what: Leaving, tabs: Vec<u32>) {
        let first = tabs.iter().copied().find(|&id| self.locate(|t| t.id == id));
        let Some((i, web)) = first.and_then(|id| self.index_of(id)).and_then(|i| Some((i, self.w.tabs[i].web.clone()?))) else {
            return self.leave(what);
        };
        if let Leaving::Sleep(_) = what {
            return; // It can as well stay awake.
        }
        // One question at a time, each over the page it is about.
        if matches!(what, Leaving::Tab(_) | Leaving::Remove(_)) && self.w.window.attachedSheet().is_some() {
            return after(0.2, move || dispatch(Event::Unsaved(what, tabs.clone())));
        }
        // The one it is about is in front while it is asked.
        if i != self.w.active {
            self.activate(i);
            self.layout();
        }
        let (title, buttons): (_, &'static [&'static str]) = match what {
            Leaving::Window(_) => ("Close this window?", &["Close", "Stay"]),
            Leaving::Quit => ("Quit Dim?", &["Quit", "Stay"]),
            _ => ("Leave this page?", &["Leave", "Stay"]),
        };
        let text = match (what, tabs.len()) {
            (Leaving::Window(_) | Leaving::Quit, n) if n > 1 => format!("What you typed on {n} pages may not be saved."),
            _ => "What you typed here may not be saved.".to_string(),
        };
        let id = Retained::as_ptr(&web) as usize;
        // (Asked twice: only the last counts.)
        crate::dialogs::dismiss(id);
        let q = crate::dialogs::Question { title: title.into(), text, buttons, field: None, mute: false };
        crate::dialogs::ask(self.mtm, id, "", Some(self.w.window.clone()), q, move |a| {
            if a.button == 0 {
                dispatch(Event::Leave(what));
            }
        });
    }

    /// Nothing is lost, or the user does not mind.
    pub(super) fn leave(&mut self, what: Leaving) {
        match what {
            Leaving::Tab(id) | Leaving::Remove(id) | Leaving::Sleep(id) => {
                if !self.locate(|t| t.id == id) {
                    return;
                }
                let Some(i) = self.index_of(id) else { return };
                match what {
                    Leaving::Tab(_) => self.close_tab_now(i),
                    Leaving::Remove(_) => self.remove_tab(i),
                    _ if self.on_screen().contains(&i) => {}
                    _ => {
                        self.unload(i);
                        self.layout();
                    }
                }
            }
            Leaving::Window(n) => {
                if self.focus(n) {
                    self.w.window.close();
                }
            }
            Leaving::Quit => {
                self.may_quit = true;
                request_quit(self.mtm);
            }
        }
    }
}
