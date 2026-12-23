//! How web extensions see Dim: one window object and one object per tab,
//! which WebKit queries when an extension uses the `tabs`/`windows` APIs.
//!
//! These objects never touch the app state directly (WebKit may call them
//! while a handler is running): they read the web view and a few cached
//! values, and send `Event`s for anything that changes the UI.

use crate::app::{Event, dispatch};
use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSWindow;
use objc2_foundation::*;
use objc2_web_kit::*;
use std::cell::{Cell, RefCell};

thread_local! {
    /// Every open browser window, and the one the user is in.
    static WINDOWS: RefCell<Vec<Retained<ExtWindow>>> = const { RefCell::new(Vec::new()) };
    static FOCUSED: RefCell<Option<Retained<ExtWindow>>> = const { RefCell::new(None) };
}

pub fn windows() -> Vec<Retained<ExtWindow>> {
    WINDOWS.with(|w| w.borrow().clone())
}

pub fn focused() -> Option<Retained<ExtWindow>> {
    FOCUSED.with(|w| w.borrow().clone()).or_else(|| windows().into_iter().next())
}

pub fn add_window(window: &Retained<ExtWindow>) {
    WINDOWS.with(|w| w.borrow_mut().push(window.clone()));
    set_focused(window);
}

pub fn remove_window(window: &Retained<ExtWindow>) {
    WINDOWS.with(|w| w.borrow_mut().retain(|x| Retained::as_ptr(x) != Retained::as_ptr(window)));
    FOCUSED.with(|f| {
        let gone = f.borrow().as_ref().map(|x| Retained::as_ptr(x) == Retained::as_ptr(window)).unwrap_or(false);
        if gone {
            *f.borrow_mut() = None;
        }
    });
}

pub fn set_focused(window: &Retained<ExtWindow>) {
    FOCUSED.with(|w| *w.borrow_mut() = Some(window.clone()));
}

pub struct TabIvars {
    id: u32,
    /// None while the tab sleeps; then it says where, and by what title.
    web: RefCell<Option<Retained<WKWebView>>>,
    asleep: RefCell<(String, String)>,
    index: Cell<usize>,
    selected: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject allows subclassing; no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimExtTab"]
    #[ivars = TabIvars]
    pub struct ExtTab;

    unsafe impl NSObjectProtocol for ExtTab {}

    unsafe impl WKWebExtensionTab for ExtTab {
        #[unsafe(method_id(windowForWebExtensionContext:))]
        fn window(&self, _ctx: &WKWebExtensionContext) -> Option<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
            // The window whose tab list holds this tab.
            let id = self.ivars().id;
            windows().into_iter().find(|w| w.ivars().tabs.borrow().iter().any(|t| t.ivars().id == id)).map(ProtocolObject::from_retained)
        }

        #[unsafe(method(indexInWindowForWebExtensionContext:))]
        fn index(&self, _ctx: &WKWebExtensionContext) -> NSUInteger {
            self.ivars().index.get()
        }

        #[unsafe(method_id(webViewForWebExtensionContext:))]
        fn web_view(&self, _ctx: &WKWebExtensionContext) -> Option<Retained<WKWebView>> {
            self.web()
        }

        #[unsafe(method_id(titleForWebExtensionContext:))]
        fn title(&self, _ctx: &WKWebExtensionContext) -> Option<Retained<NSString>> {
            self.web().map_or_else(|| Some(NSString::from_str(&self.ivars().asleep.borrow().1)), |web| unsafe { web.title() })
        }

        #[unsafe(method_id(urlForWebExtensionContext:))]
        fn url(&self, _ctx: &WKWebExtensionContext) -> Option<Retained<NSURL>> {
            self.web().map_or_else(|| NSURL::URLWithString(&NSString::from_str(&self.ivars().asleep.borrow().0)), |web| unsafe { web.URL() })
        }

        #[unsafe(method(isLoadingCompleteForWebExtensionContext:))]
        fn loading_complete(&self, _ctx: &WKWebExtensionContext) -> bool {
            !self.web().is_some_and(|web| unsafe { web.isLoading() })
        }

        #[unsafe(method(isSelectedForWebExtensionContext:))]
        fn selected(&self, _ctx: &WKWebExtensionContext) -> bool {
            self.ivars().selected.get()
        }

        #[unsafe(method(loadURL:forWebExtensionContext:completionHandler:))]
        fn load_url(&self, url: &NSURL, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            // Dim's own links are for its own pages.
            if url.scheme().is_none_or(|s| s.to_string() != "dim") {
                match self.web() {
                    Some(web) => drop(unsafe { web.loadRequest(&NSURLRequest::requestWithURL(url)) }),
                    None => dispatch(Event::ExtLoad(self.ivars().id, url.absoluteString().map(|s| s.to_string()).unwrap_or_default())),
                }
            }
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(reloadFromOrigin:forWebExtensionContext:completionHandler:))]
        fn reload(&self, from_origin: bool, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            if let Some(web) = self.web() {
                unsafe { if from_origin { web.reloadFromOrigin() } else { web.reload() } };
            }
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(goBackForWebExtensionContext:completionHandler:))]
        fn go_back(&self, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            if let Some(web) = self.web() {
                unsafe { web.goBack() };
            }
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(goForwardForWebExtensionContext:completionHandler:))]
        fn go_forward(&self, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            if let Some(web) = self.web() {
                unsafe { web.goForward() };
            }
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(activateForWebExtensionContext:completionHandler:))]
        fn activate(&self, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            dispatch(Event::ExtActivate(self.ivars().id));
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(closeForWebExtensionContext:completionHandler:))]
        fn close(&self, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            dispatch(Event::ExtClose(self.ivars().id));
            done.call((std::ptr::null_mut(),));
        }
    }
);

impl ExtTab {
    pub fn new(mtm: MainThreadMarker, id: u32, web: Option<&Retained<WKWebView>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TabIvars { id, web: RefCell::new(web.cloned()), asleep: RefCell::default(), index: Cell::new(0), selected: Cell::new(false) });
        unsafe { msg_send![super(this), init] }
    }

    fn web(&self) -> Option<Retained<WKWebView>> {
        self.ivars().web.borrow().clone()
    }

    pub fn set_web(&self, web: Option<&Retained<WKWebView>>) {
        *self.ivars().web.borrow_mut() = web.cloned();
    }

    pub fn sleeps_at(&self, url: &str, title: &str) {
        *self.ivars().asleep.borrow_mut() = (url.into(), title.into());
    }

    pub fn proto(this: &Retained<Self>) -> Retained<ProtocolObject<dyn WKWebExtensionTab>> {
        ProtocolObject::from_retained(this.clone())
    }
}

pub struct WindowIvars {
    window: Retained<NSWindow>,
    private: bool,
    tabs: RefCell<Vec<Retained<ExtTab>>>,
    active: Cell<usize>,
}

define_class!(
    // SAFETY: NSObject allows subclassing; no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimExtWindow"]
    #[ivars = WindowIvars]
    pub struct ExtWindow;

    unsafe impl NSObjectProtocol for ExtWindow {}

    unsafe impl WKWebExtensionWindow for ExtWindow {
        #[unsafe(method_id(tabsForWebExtensionContext:))]
        fn tabs(&self, _ctx: &WKWebExtensionContext) -> Retained<NSArray<ProtocolObject<dyn WKWebExtensionTab>>> {
            let tabs: Vec<_> = self.ivars().tabs.borrow().iter().map(ExtTab::proto).collect();
            NSArray::from_retained_slice(&tabs)
        }

        #[unsafe(method_id(activeTabForWebExtensionContext:))]
        fn active_tab(&self, _ctx: &WKWebExtensionContext) -> Option<Retained<ProtocolObject<dyn WKWebExtensionTab>>> {
            self.ivars().tabs.borrow().get(self.ivars().active.get()).map(ExtTab::proto)
        }

        #[unsafe(method(windowTypeForWebExtensionContext:))]
        fn window_type(&self, _ctx: &WKWebExtensionContext) -> WKWebExtensionWindowType {
            WKWebExtensionWindowType::Normal
        }

        #[unsafe(method(windowStateForWebExtensionContext:))]
        fn window_state(&self, _ctx: &WKWebExtensionContext) -> WKWebExtensionWindowState {
            WKWebExtensionWindowState::Normal
        }

        #[unsafe(method(isPrivateForWebExtensionContext:))]
        fn is_private(&self, _ctx: &WKWebExtensionContext) -> bool {
            self.ivars().private
        }

        #[unsafe(method(frameForWebExtensionContext:))]
        fn frame(&self, _ctx: &WKWebExtensionContext) -> NSRect {
            self.ivars().window.frame()
        }

        #[unsafe(method(focusForWebExtensionContext:completionHandler:))]
        fn focus(&self, _ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            self.ivars().window.makeKeyAndOrderFront(None);
            done.call((std::ptr::null_mut(),));
        }
    }
);

impl ExtWindow {
    pub fn new(mtm: MainThreadMarker, window: &Retained<NSWindow>, private: bool) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WindowIvars { window: window.clone(), private, tabs: RefCell::new(Vec::new()), active: Cell::new(0) });
        unsafe { msg_send![super(this), init] }
    }

    pub fn proto(this: &Retained<Self>) -> Retained<ProtocolObject<dyn WKWebExtensionWindow>> {
        ProtocolObject::from_retained(this.clone())
    }

    /// Mirror the app's tab order and active tab.
    pub fn sync(&self, tabs: Vec<Retained<ExtTab>>, active: usize) {
        for (i, t) in tabs.iter().enumerate() {
            t.ivars().index.set(i);
            t.ivars().selected.set(i == active);
        }
        self.ivars().active.set(active);
        *self.ivars().tabs.borrow_mut() = tabs;
    }
}
