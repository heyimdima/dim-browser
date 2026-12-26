//! One Objective-C object that receives every callback (window, web views,
//! palette input, menu, KVO) and turns it into an `Event`.

use crate::app::{self, NAMING, Download, Event, Key, dispatch, dispatch_to};
use objc2::runtime::ProtocolObject;
use crate::dialogs::{self, Answer, Question};
use crate::menu;
use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;
use objc2::class;
use std::ffi::c_void;

/// What identifies a certificate: the SHA-256 of the site's own one.
pub type Leaf = [u8; 32];

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecTrustCopyCertificateChain(trust: *const AnyObject) -> *mut NSArray<AnyObject>;
    fn SecCertificateCopyData(certificate: *const AnyObject) -> *mut NSData;
}

/// The site's certificate out of what it was judged by (a SecTrust).
fn leaf_of(trust: *const AnyObject) -> Option<Leaf> {
    if trust.is_null() {
        return None;
    }
    let chain = unsafe { Retained::from_raw(SecTrustCopyCertificateChain(trust)) }?;
    let data = unsafe { Retained::from_raw(SecCertificateCopyData(&*chain.firstObject()?)) }?;
    Some(crate::host::sha256(&data.to_vec()))
}

/// Does it show an extension's own page?
fn is_extension(web: &WKWebView) -> bool {
    unsafe { web.URL() }.and_then(|u| u.scheme()).map(|s| s.to_string() == "webkit-extension").unwrap_or(false)
}

/// Whether `web` shows an extension's own page and `target` is a website. A
/// web view set up for an extension can only ever show that extension's
/// pages, so the site needs an ordinary tab.
pub fn leaves_extension(web: &WKWebView, target: &str) -> bool {
    is_extension(web) && (target.starts_with("https://") || target.starts_with("http://"))
}

/// "https://example.com" (with the port when it is not the default).
fn origin_text(origin: &WKSecurityOrigin) -> String {
    unsafe {
        let port = origin.port();
        format!("{}://{}{}", origin.protocol(), origin.host(), if port > 0 { format!(":{port}") } else { String::new() })
    }
}

/// Answer a site's request to use `what` ("camera", "microphone",
/// "location"): from memory if it was answered before, otherwise by asking.
fn site_permission(web: &WKWebView, origin: &str, what: &[&str]) -> bool {
    let mtm = web.mtm();
    // `None` when that cannot be told right now: then nothing is kept.
    let window = app::private_window(ptr(web));
    let private = window.flatten();
    let known: Vec<Option<bool>> = what.iter().map(|w| crate::perms::decision(origin, w, private)).collect();
    if known.iter().all(|k| k.is_some()) {
        return known.iter().all(|k| *k == Some(true));
    }
    // Tests answer without a dialog.
    let (allowed, keep) = match std::env::var("DIM_TEST_PERMISSION") {
        Ok(v) => (v == "allow", true),
        Err(_) => {
            let host = origin.split("://").nth(1).unwrap_or(origin);
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&format!("Allow “{host}” to use your {}?", what.join(" and "))));
            if private.is_none() {
                alert.setInformativeText(ns_string!("You can change this later in Settings, under Site Permissions."));
            }
            alert.addButtonWithTitle(ns_string!("Allow"));
            alert.addButtonWithTitle(ns_string!("Don’t Allow"));
            alert.setShowsSuppressionButton(true);
            if let Some(remember) = alert.suppressionButton() {
                remember.setTitle(if private.is_some() { ns_string!("Remember until this window closes") } else { ns_string!("Remember for this site") });
                remember.setState(NSControlStateValueOn);
            }
            let allowed = alert.runModal() == NSAlertFirstButtonReturn;
            let keep = alert.suppressionButton().map(|b| b.state() == NSControlStateValueOn).unwrap_or(false);
            (allowed, keep)
        }
    };
    if keep && window.is_some() {
        for w in what {
            crate::perms::remember(origin, w, allowed, private);
        }
        dispatch(Event::PermissionsChanged);
    }
    allowed
}

/// The number of the window a notification is about.
fn window_of(n: &NSNotification) -> Option<isize> {
    n.object().and_then(|o| o.downcast::<NSWindow>().ok()).map(|w| w.windowNumber())
}

fn ptr(web: &WKWebView) -> usize {
    web as *const WKWebView as usize
}

/// Of what WebKit tells about how far a page is drawn: its first layout that is
/// not empty. (`_WKRenderingProgressEventFirstVisuallyNonEmptyLayout`)
pub const WORTH_SEEING: usize = 1 << 1;

/// Say so once what is laid out in a page is on screen too.
fn once_drawn(web: &WKWebView) {
    let ptr = ptr(web);
    if !web.respondsToSelector(sel!(_doAfterNextPresentationUpdate:)) {
        return dispatch(Event::Drawn(ptr));
    }
    let done = block2::RcBlock::new(move || dispatch(Event::Drawn(ptr)));
    let _: () = unsafe { msg_send![web, _doAfterNextPresentationUpdate: &*done] };
}

fn nav_ptr(nav: Option<&WKNavigation>) -> usize {
    nav.map_or(0, |n| n as *const WKNavigation as usize)
}

fn target_of(action: &WKNavigationAction) -> String {
    unsafe { action.request().URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default()
}

/// Did the user's own click or key press lead to this? Each counts once, so
/// one click cannot open a dozen tabs. Not public API: without it every
/// page may open tabs, as before.
fn by_user(action: &WKNavigationAction) -> bool {
    unsafe {
        if !action.respondsToSelector(sel!(_userInitiatedAction)) {
            return true;
        }
        let gesture: Option<Retained<AnyObject>> = msg_send![action, _userInitiatedAction];
        let Some(gesture) = gesture else { return false };
        let used: bool = msg_send![&*gesture, isConsumed];
        if !used {
            let _: () = msg_send![&*gesture, consume];
        }
        !used
    }
}

/// The address of Dim's own page that a link is on, if it is on one: the
/// page itself asked, not one that opened it or sits elsewhere.
fn own_page_of(web: &WKWebView, action: &WKNavigationAction) -> Option<String> {
    let msg: Option<Retained<WKFrameInfo>> = unsafe { action.sourceFrame() };
    let frame = msg?;
    let origin = unsafe { frame.securityOrigin() };
    let same = unsafe { frame.webView() }.is_some_and(|w| ptr(&w) == ptr(web));
    (same && unsafe { frame.isMainFrame() } && unsafe { origin.protocol() }.to_string() == "dim").then(|| format!("dim://{}/", unsafe { origin.host() }))
}

/// The host a frame shows, and how a dialog from there introduces itself.
fn says(web: &WKWebView, frame: &WKFrameInfo) -> (String, String) {
    let origin = unsafe { frame.securityOrigin() };
    let (kind, host, port) = unsafe { (origin.protocol().to_string(), origin.host().to_string(), origin.port()) };
    let name = match kind.as_str() {
        "http" | "https" if !host.is_empty() => format!("{host}{}", if port > 0 { format!(":{port}") } else { String::new() }),
        "webkit-extension" => "This extension".to_string(),
        _ => "This page".to_string(),
    };
    let around = app::page_host(web);
    let inside = !unsafe { frame.isMainFrame() } && !around.is_empty() && around != host;
    (host, if inside { format!("{name}, inside {around}, says") } else { format!("{name} says") })
}

/// Ask what a page wants to know, on its own window with its tab in front.
/// A page that has been stopped gets the last button.
fn page_dialog(web: &WKWebView, frame: &WKFrameInfo, text: &NSString, field: Option<String>, buttons: &'static [&'static str], done: impl FnOnce(Answer) + 'static) {
    let id = ptr(web);
    let Some(mute) = dialogs::turn(id) else {
        return done(Answer { button: buttons.len() - 1, text: String::new() });
    };
    app::bring_to_front(id);
    let (host, title) = says(web, frame);
    dialogs::ask(web.mtm(), id, &host, web.window(), Question { title, text: text.to_string(), buttons, field, mute }, done);
}

/// Is this for another app rather than a page ("mailto:…", "zoommtg://…")?
fn for_an_app(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
    let fine = scheme.len() < url.len() && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    fine && !scheme.starts_with("webkit") && !["http", "https", "about", "blob", "data", "file", "javascript", "dim", "applewebdata"].contains(&scheme.as_str())
}

/// The name of the app that opens such an address, if there is one.
fn app_for(url: &NSURL) -> Option<String> {
    if std::env::var_os("DIM_TEST").is_some() {
        return url.scheme().filter(|s| s.to_string() != "dim-nobody").map(|_| "Other App".to_string());
    }
    let path = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(url)?.path()?.to_string();
    std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned())
}

/// A page wants to open another app. Writing a mail is what a click on an
/// address is for; anything else is asked first.
fn open_in_app(web: &WKWebView, target: &str, clicked: bool) {
    let id = ptr(web);
    let Some(url) = NSURL::URLWithString(&NSString::from_str(target)) else { return dispatch(Event::LeftEmpty(id)) };
    let Some(name) = app_for(&url) else {
        dispatch(Event::Notice(format!("no app here opens “{}” links", target.split(':').next().unwrap_or(""))));
        return dispatch(Event::LeftEmpty(id));
    };
    let open = move || {
        if std::env::var_os("DIM_TEST").is_some() {
            eprintln!("dim: would open {}", url.absoluteString().map(|s| s.to_string()).unwrap_or_default());
        } else {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    };
    if clicked && target.to_ascii_lowercase().starts_with("mailto:") {
        open();
        return dispatch(Event::LeftEmpty(id));
    }
    let Some(mute) = dialogs::turn(id) else { return dispatch(Event::LeftEmpty(id)) };
    app::bring_to_front(id);
    let host = app::page_host(web);
    let who = if host.is_empty() { "This page" } else { &host };
    let q = Question { title: format!("Open “{name}”?"), text: format!("{who} wants to open a link in it."), buttons: &["Open", "Cancel"], field: None, mute };
    dialogs::ask(web.mtm(), id, &host, web.window(), q, move |a| {
        if a.button == 0 {
            open();
        }
        dispatch(Event::LeftEmpty(id));
    });
}

/// The window and tag of the field a notification is about, if that is one
/// naming a folder or a space.
fn named(object: Option<Retained<AnyObject>>) -> Option<(Option<isize>, isize)> {
    let field = object?.downcast::<NSTextField>().ok()?;
    (field.tag() >= NAMING).then(|| (field.window().map(|w| w.windowNumber()), field.tag()))
}

/// A press outside the field naming a folder or a space ends that. (Most of Dim's views
/// never take the keyboard, so the field would not notice by itself.)
pub fn press(ev: &NSEvent) {
    let Some(window) = MainThreadMarker::new().and_then(|m| ev.window(m)) else { return };
    let Some(editor) = window.firstResponder().and_then(|r| r.downcast::<NSTextView>().ok()) else { return };
    let mut over: Option<Retained<NSView>> = Some(Retained::into_super(Retained::into_super(editor)));
    while let Some(v) = over {
        if let Some(field) = v.downcast_ref::<NSTextField>() {
            let p = field.convertPoint_fromView(ev.locationInWindow(), None);
            let b = field.bounds();
            let inside = p.x >= 0.0 && p.y >= 0.0 && p.x <= b.size.width && p.y <= b.size.height;
            if field.tag() >= NAMING && !inside {
                dispatch_to(Some(window.windowNumber()), Event::NameDone(field.tag(), true));
            }
            return;
        }
        over = unsafe { v.superview() };
    }
}

define_class!(
    // SAFETY: NSObject allows subclassing; Handler has no Drop and no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimHandler"]
    pub struct Handler;

    impl Handler {
        #[unsafe(method(menu:))]
        fn menu(&self, sender: &NSMenuItem) {
            if let Some(cmd) = menu::command_for(sender.tag()) {
                dispatch(Event::Cmd(cmd));
            }
        }

        #[unsafe(method(spaceMenu:))]
        fn space_menu(&self, sender: &NSMenuItem) {
            // Right-click menus say which window they are about, and what in it.
            let about = sender.representedObject().and_then(|o| o.downcast::<NSString>().ok()).map(|s| s.to_string()).unwrap_or_default();
            let mut about = about.split(' ').filter_map(|n| n.parse::<isize>().ok());
            let (window, id, arg) = (about.next(), about.next().unwrap_or(0), about.next().unwrap_or(0));
            dispatch_to(window, Event::SpaceMenu { code: sender.tag(), id: id as u32, arg });
        }

        // Sparkle found a newer release (SPUUpdaterDelegate).
        #[unsafe(method(updater:didFindValidUpdate:))]
        fn update_found(&self, _updater: &AnyObject, item: &AnyObject) {
            let version: Option<Retained<NSString>> = unsafe { msg_send![item, displayVersionString] };
            dispatch(Event::Update(version.map(|v| v.to_string())));
        }

        // A control in the Settings window changed.
        #[unsafe(method(settingChanged:))]
        fn setting_changed(&self, sender: &NSControl) {
            dispatch(Event::Setting(sender.tag()));
        }

        #[unsafe(method(extMenu:))]
        fn ext_menu(&self, sender: &NSMenuItem) {
            dispatch(Event::ExtMenu(sender.tag()));
        }

        // File → New Window (tag 0) / New Private Window (tag 1).
        #[unsafe(method(newWindow:))]
        fn new_window(&self, sender: &NSMenuItem) {
            dispatch(Event::NewWindow(sender.tag() == 1));
        }

        #[unsafe(method(makeDefault:))]
        fn make_default(&self, _sender: &NSMenuItem) {
            dispatch(Event::MakeDefault);
        }

        #[unsafe(method(toggleBlocker:))]
        fn toggle_blocker(&self, _sender: &NSMenuItem) {
            dispatch(Event::ToggleBlocker);
        }

        // Not public API: WebKit reports each request a rule list acted on.
        // If WebKit stops calling it, only the blocked counter is lost.
        #[unsafe(method(_webView:contentRuleListWithIdentifier:performedAction:forURL:))]
        fn rule_list_action(&self, web: &WKWebView, identifier: &NSString, action: &AnyObject, url: &NSURL) {
            thread_local!(static LAST: std::cell::RefCell<(String, String)> = Default::default());
            let blocked: bool = unsafe { msg_send![action, blockedLoad] };
            if !blocked {
                return;
            }
            // One request that several lists block is reported for each.
            let now = (identifier.to_string(), url.absoluteString().map(|u| u.to_string()).unwrap_or_default());
            let last = LAST.replace(now.clone());
            if last.1 != now.1 || last.0 == now.0 {
                dispatch(Event::Blocked(ptr(web)));
            }
        }

        // KVO on each web view; the context is the tab id.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(&self, _key: Option<&NSString>, _object: *mut AnyObject, _change: *mut AnyObject, context: *mut c_void) {
            dispatch(Event::Web(context as usize as u32));
        }
    }

    unsafe impl NSObjectProtocol for Handler {}

    unsafe impl NSApplicationDelegate for Handler {
        // macOS has perhaps just asked about the default browser.
        #[unsafe(method(applicationDidBecomeActive:))]
        fn did_become_active(&self, _n: &NSNotification) {
            dispatch(Event::Active);
        }

        #[unsafe(method(applicationDidResignActive:))]
        fn did_resign_active(&self, _n: &NSNotification) {
            dispatch(Event::Inactive);
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            app::should_quit(self.mtm())
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_reopen(&self, _app: &NSApplication, visible: bool) -> bool {
            if !visible {
                dispatch(Event::Reopen);
            }
            true
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn terminate_after_last_window(&self, _app: &NSApplication) -> bool {
            true
        }

        // Links opened from other apps, or Dim as the default browser.
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            for url in urls.iter() {
                if let Some(s) = url.absoluteString() {
                    dispatch(Event::Open { url: s.to_string(), background: false });
                }
            }
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {
            app::shutdown();
        }
    }

    unsafe impl NSWindowDelegate for Handler {
        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, n: &NSNotification) {
            dispatch_to(window_of(n), Event::Layout);
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn did_become_key(&self, n: &NSNotification) {
            dispatch_to(window_of(n), Event::Focused);
        }

        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, window: &NSWindow) -> bool {
            app::should_close(self.mtm(), window.windowNumber())
        }

        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, n: &NSNotification) {
            dispatch_to(window_of(n), Event::WindowClosing);
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn did_enter_fullscreen(&self, n: &NSNotification) {
            dispatch_to(window_of(n), Event::Layout);
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_fullscreen(&self, n: &NSNotification) {
            dispatch_to(window_of(n), Event::Layout);
        }
    }

    unsafe impl NSControlTextEditingDelegate for Handler {
        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, n: &NSNotification) {
            if named(n.object()).is_some() {
                return dispatch_to(named(n.object()).and_then(|n| n.0), Event::NameText);
            }
            let window = n.object().and_then(|o| o.downcast::<NSView>().ok()).and_then(|v| v.window()).map(|w| w.windowNumber());
            dispatch_to(window, Event::PaletteText);
        }

        // The keyboard went elsewhere: keep the name as typed.
        #[unsafe(method(controlTextDidEndEditing:))]
        fn text_ended(&self, n: &NSNotification) {
            if let Some((window, tag)) = named(n.object()) {
                dispatch_to(window, Event::NameDone(tag, true));
            }
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, control: &NSControl, _view: &NSTextView, selector: Sel) -> bool {
            if control.tag() >= NAMING {
                let (enter, escape) = (selector == sel!(insertNewline:), selector == sel!(cancelOperation:));
                if enter || escape {
                    dispatch_to(control.window().map(|w| w.windowNumber()), Event::NameDone(control.tag(), enter));
                }
                return (enter || escape).into();
            }
            let shift = NSApplication::sharedApplication(self.mtm())
                .currentEvent()
                .map(|e| e.modifierFlags().contains(NSEventModifierFlags::Shift))
                .unwrap_or(false);
            let key = if selector == sel!(insertNewline:) {
                Some(Key::Enter(shift))
            } else if selector == sel!(cancelOperation:) {
                Some(Key::Escape)
            } else if selector == sel!(moveUp:) || selector == sel!(insertBacktab:) {
                Some(Key::Up)
            } else if selector == sel!(moveDown:) || selector == sel!(insertTab:) {
                Some(Key::Down)
            } else {
                None
            };
            let handled = key.is_some();
            if let Some(key) = key {
                dispatch_to(control.window().map(|w| w.windowNumber()), Event::PaletteKey(key));
            }
            handled
        }
    }

    unsafe impl NSTextFieldDelegate for Handler {}

    unsafe impl WKNavigationDelegate for Handler {
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start(&self, web: &WKWebView, nav: Option<&WKNavigation>) {
            dispatch(Event::NavStarted(ptr(web), nav_ptr(nav)));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, web: &WKWebView, nav: Option<&WKNavigation>) {
            dispatch(Event::NavCommitted(ptr(web), nav_ptr(nav)));
        }

        // (Not public.)
        #[unsafe(method(_webView:renderingProgressDidChange:))]
        fn rendering_progress(&self, web: &WKWebView, events: usize) {
            if events & WORTH_SEEING != 0 {
                once_drawn(web);
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, web: &WKWebView, _nav: Option<&WKNavigation>) {
            // (A page with next to nothing on it.)
            once_drawn(web);
            dispatch(Event::Finished(ptr(web)));
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(&self, web: &WKWebView, nav: Option<&WKNavigation>, error: &NSError) {
            let info = error.userInfo();
            let trust = info.objectForKey(ns_string!("NSURLErrorFailingURLPeerTrustErrorKey"));
            let leaf = leaf_of(trust.as_deref().map_or(std::ptr::null(), |t| t));
            // The first key is the documented one; older systems also gave text.
            let url = info
                .objectForKey(ns_string!("NSErrorFailingURLKey"))
                .and_then(|o| o.downcast::<NSURL>().ok())
                .and_then(|u| u.absoluteString())
                .or_else(|| info.objectForKey(ns_string!("NSErrorFailingURLStringKey")).and_then(|o| o.downcast::<NSString>().ok()))
                .map(|s| s.to_string())
                .unwrap_or_default();
            dispatch(Event::Failed { web: ptr(web), nav: nav_ptr(nav), url, message: error.localizedDescription().to_string(), code: error.code() as i64, leaf });
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(&self, web: &WKWebView, _nav: Option<&WKNavigation>, _error: &NSError) {
            dispatch(Event::Finished(ptr(web)));
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_terminated(&self, web: &WKWebView) {
            dispatch(Event::Crashed(ptr(web)));
        }

        // ⌘-click and middle-click open links in a background tab.
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(&self, web: &WKWebView, action: &WKNavigationAction, decision: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let (flags, button, kind) = unsafe { (action.modifierFlags(), action.buttonNumber(), action.navigationType()) };
            let link = kind == WKNavigationType::LinkActivated;
            let wants_tab = link && (flags.contains(NSEventModifierFlags::Command) || button == 2);
            let main = unsafe { action.targetFrame() }.map(|f| unsafe { f.isMainFrame() }).unwrap_or(false);
            let target = target_of(action);
            let mut policy = WKNavigationActionPolicy::Cancel;
            if target.starts_with("dim:") {
                // Dim's own pages and the links on them. Anything else that
                // leads here, a web page's doing, goes nowhere.
                if app::own_page_expected(&target) {
                    policy = WKNavigationActionPolicy::Allow;
                } else if let Some(page) = own_page_of(web, action) {
                    dispatch(Event::Internal { web: ptr(web), page, link: target, clicked: link });
                }
            } else if main && !wants_tab && leaves_extension(web, &target) {
                // An extension's own page is going to a website (1Password's
                // Sign in): WebKit would drop that without a word.
                dispatch(Event::Open { url: target, background: false });
            } else if for_an_app(&target) {
                // A frame needs the user's click for it, or an ad could ask.
                let clicked = by_user(action);
                if clicked || main || unsafe { action.targetFrame() }.is_none() {
                    open_in_app(web, &target, clicked);
                }
            } else if wants_tab && !target.is_empty() {
                // (A script can make up a ⌘-click too.)
                dispatch(if by_user(action) {
                    Event::OpenFrom { web: ptr(web), url: target, background: !flags.contains(NSEventModifierFlags::Shift) }
                } else {
                    Event::PopupBlocked(ptr(web), target)
                });
            } else if unsafe { action.shouldPerformDownload() } {
                // Links with a `download` attribute.
                policy = WKNavigationActionPolicy::Download;
            } else {
                policy = WKNavigationActionPolicy::Allow;
            }
            decision.call((policy,));
        }

        // Anything WebKit cannot show, or the server marks as an
        // attachment, is saved instead.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(&self, _web: &WKWebView, response: &WKNavigationResponse, decision: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let attachment = unsafe { response.response() }
                .downcast::<NSHTTPURLResponse>()
                .ok()
                .and_then(|r| r.valueForHTTPHeaderField(ns_string!("Content-Disposition")))
                .map(|v| v.to_string().to_ascii_lowercase().starts_with("attachment"))
                .unwrap_or(false);
            let download = attachment || !unsafe { response.canShowMIMEType() };
            decision.call((if download { WKNavigationResponsePolicy::Download } else { WKNavigationResponsePolicy::Allow },));
        }

        // Sign-in prompts for password-protected sites, and certificates
        // the user chose to accept for a host.
        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn auth_challenge(&self, _web: &WKWebView, challenge: &NSURLAuthenticationChallenge, done: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
            let space = challenge.protectionSpace();
            let method = space.authenticationMethod().to_string();
            let host = space.host().to_string();
            if method == "NSURLAuthenticationMethodServerTrust" {
                let trust: *mut AnyObject = unsafe { msg_send![&*space, serverTrust] };
                if app::cert_accepted_for(&host) && leaf_of(trust).is_some_and(|leaf| app::cert_allowed(&host, space.port(), leaf)) {
                    let cred: Retained<NSURLCredential> = unsafe { msg_send![class!(NSURLCredential), credentialForTrust: trust] };
                    done.call((NSURLSessionAuthChallengeDisposition::UseCredential, Retained::as_ptr(&cred) as *mut _));
                    return;
                }
                done.call((NSURLSessionAuthChallengeDisposition::PerformDefaultHandling, std::ptr::null_mut()));
                return;
            }
            let password = method == "NSURLAuthenticationMethodHTTPBasic" || method == "NSURLAuthenticationMethodHTTPDigest" || method == "NSURLAuthenticationMethodDefault";
            if !password {
                done.call((NSURLSessionAuthChallengeDisposition::PerformDefaultHandling, std::ptr::null_mut()));
                return;
            }
            if challenge.previousFailureCount() >= 3 {
                done.call((NSURLSessionAuthChallengeDisposition::CancelAuthenticationChallenge, std::ptr::null_mut()));
                return;
            }
            // Tests answer without a dialog.
            let answer = match std::env::var("DIM_TEST_AUTH") {
                Ok(v) => v.split_once(':').map(|(u, p)| (u.to_string(), p.to_string())),
                Err(_) => {
                    let mtm = self.mtm();
                    let alert = NSAlert::new(mtm);
                    alert.setMessageText(&NSString::from_str(&format!("Sign in to {host}")));
                    if let Some(realm) = space.realm() {
                        alert.setInformativeText(&NSString::from_str(&format!("The site says: “{}”", crate::palette::truncate(&realm.to_string(), 200))));
                    }
                    alert.addButtonWithTitle(ns_string!("Sign In"));
                    alert.addButtonWithTitle(ns_string!("Cancel"));
                    let user = NSTextField::textFieldWithString(ns_string!(""), mtm);
                    user.setPlaceholderString(Some(ns_string!("Name")));
                    user.setFrame(NSRect::new(NSPoint::new(0.0, 30.0), NSSize::new(240.0, 24.0)));
                    let pass = NSSecureTextField::new(mtm);
                    pass.setPlaceholderString(Some(ns_string!("Password")));
                    pass.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(240.0, 24.0)));
                    let holder = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(240.0, 54.0)));
                    holder.addSubview(&user);
                    holder.addSubview(&pass);
                    alert.setAccessoryView(Some(&holder));
                    alert.window().setInitialFirstResponder(Some(&user));
                    (alert.runModal() == NSAlertFirstButtonReturn).then(|| (user.stringValue().to_string(), pass.stringValue().to_string()))
                }
            };
            match answer {
                Some((user, pass)) => {
                    let cred = NSURLCredential::credentialWithUser_password_persistence(&NSString::from_str(&user), &NSString::from_str(&pass), NSURLCredentialPersistence::ForSession);
                    done.call((NSURLSessionAuthChallengeDisposition::UseCredential, Retained::as_ptr(&cred) as *mut _));
                }
                None => done.call((NSURLSessionAuthChallengeDisposition::CancelAuthenticationChallenge, std::ptr::null_mut())),
            }
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_became_download(&self, web: &WKWebView, _action: &WKNavigationAction, download: &WKDownload) {
            dispatch(Event::LeftEmpty(ptr(web)));
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        // "Download Image" and "Download Linked File" in the right-click
        // menu. WebKit hands these downloads to this method, which is not
        // public API; without it they start with nobody listening and are
        // dropped.
        #[unsafe(method(_webView:contextMenuDidCreateDownload:))]
        fn context_menu_download(&self, _web: &WKWebView, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_became_download(&self, web: &WKWebView, _response: &WKNavigationResponse, download: &WKDownload) {
            dispatch(Event::LeftEmpty(ptr(web)));
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }
    }

    unsafe impl WKWebExtensionControllerDelegate for Handler {
        #[unsafe(method_id(webExtensionController:openWindowsForExtensionContext:))]
        fn ext_windows(&self, _c: &WKWebExtensionController, _ctx: &WKWebExtensionContext) -> Retained<NSArray<ProtocolObject<dyn WKWebExtensionWindow>>> {
            let windows: Vec<_> = crate::ext::windows().iter().map(crate::ext::ExtWindow::proto).collect();
            NSArray::from_retained_slice(&windows)
        }

        #[unsafe(method_id(webExtensionController:focusedWindowForExtensionContext:))]
        fn ext_focused(&self, _c: &WKWebExtensionController, _ctx: &WKWebExtensionContext) -> Option<Retained<ProtocolObject<dyn WKWebExtensionWindow>>> {
            crate::ext::focused().as_ref().map(crate::ext::ExtWindow::proto)
        }

        // An extension asks for more permissions while running.
        #[unsafe(method(webExtensionController:promptForPermissions:inTab:forExtensionContext:completionHandler:))]
        fn ext_permissions(&self, _c: &WKWebExtensionController, permissions: &NSSet<WKWebExtensionPermission>, _tab: Option<&ProtocolObject<dyn WKWebExtensionTab>>, ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(std::ptr::NonNull<NSSet<WKWebExtensionPermission>>, *mut NSDate)>) {
            let allow = std::env::var_os("DIM_TEST").is_some() || {
                let name = unsafe { ctx.webExtension().displayName() }.map(|s| s.to_string()).unwrap_or_else(|| "An extension".into());
                let list: Vec<String> = permissions.iter().map(|p| p.to_string()).collect();
                let alert = NSAlert::new(self.mtm());
                alert.setMessageText(&NSString::from_str(&format!("“{name}” wants more access")));
                alert.setInformativeText(&NSString::from_str(&list.join(", ")));
                alert.addButtonWithTitle(ns_string!("Allow"));
                alert.addButtonWithTitle(ns_string!("Don’t Allow"));
                alert.runModal() == NSAlertFirstButtonReturn
            };
            let empty = NSSet::<WKWebExtensionPermission>::new();
            let granted: &NSSet<WKWebExtensionPermission> = if allow { permissions } else { &empty };
            done.call((std::ptr::NonNull::from(granted), std::ptr::null_mut()));
        }

        // An extension's toolbar button was clicked and it has a popup.
        #[unsafe(method(webExtensionController:presentPopupForAction:forExtensionContext:completionHandler:))]
        fn ext_popup(&self, _c: &WKWebExtensionController, action: &WKWebExtensionAction, ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            if let (Some(action), Some(ctx)) = (unsafe { Retained::retain(action as *const _ as *mut WKWebExtensionAction) }, unsafe { Retained::retain(ctx as *const _ as *mut WKWebExtensionContext) }) {
                dispatch(Event::ExtPopup(action, ctx));
            }
            done.call((std::ptr::null_mut(),));
        }

        // An extension has something to say to its companion app.
        #[unsafe(method(webExtensionController:sendMessage:toApplicationWithIdentifier:forExtensionContext:replyHandler:))]
        fn ext_message(&self, _c: &WKWebExtensionController, message: &AnyObject, app: Option<&NSString>, ctx: &WKWebExtensionContext, reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>) {
            crate::native::message(message, app, ctx, reply);
        }

        #[unsafe(method(webExtensionController:connectUsingMessagePort:forExtensionContext:completionHandler:))]
        fn ext_connect(&self, _c: &WKWebExtensionController, port: &WKWebExtensionMessagePort, ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
            crate::native::connect(port, ctx, done);
        }

        // tabs.create() from an extension.
        #[unsafe(method(webExtensionController:openNewTabUsingConfiguration:forExtensionContext:completionHandler:))]
        fn ext_new_tab(&self, _c: &WKWebExtensionController, config: &WKWebExtensionTabConfiguration, ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut ProtocolObject<dyn WKWebExtensionTab>, *mut NSError)>) {
            let url = unsafe { config.url() }.and_then(|u| u.absoluteString()).map(|s| s.to_string());
            let active = unsafe { config.shouldBeActive() };
            // The extension's own pages only load in a web view it configured.
            let own = url.as_deref().map(|u| u.starts_with("webkit-extension:")).unwrap_or(false);
            let page_config = if own { unsafe { ctx.webViewConfiguration() } } else { None };
            match app::extension_tab(url, active, page_config) {
                Some(tab) => done.call((Retained::as_ptr(&tab) as *mut _, std::ptr::null_mut())),
                None => done.call((std::ptr::null_mut(), std::ptr::null_mut())),
            }
        }
    }

    unsafe impl WKDownloadDelegate for Handler {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn download_destination(&self, download: &WKDownload, response: &NSURLResponse, name: &NSString, done: &DynBlock<dyn Fn(*mut NSURL)>) {
            let status = response.downcast_ref::<NSHTTPURLResponse>().map_or(0, |r| r.statusCode());
            if status >= 400 {
                if let Some(keep) = unsafe { Retained::retain(download as *const WKDownload as *mut WKDownload) } {
                    dispatch(Event::Download(download as *const WKDownload as usize, Download::Refused(keep, name.to_string(), status)));
                }
                return done.call((std::ptr::null_mut(),));
            }
            let path = app::download_target(&name.to_string());
            let shown = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let text = path.to_string_lossy().to_string();
            let url = NSURL::fileURLWithPath(&NSString::from_str(&text));
            if let Some(keep) = unsafe { Retained::retain(download as *const WKDownload as *mut WKDownload) } {
                dispatch(Event::Download(download as *const WKDownload as usize, Download::Started(shown, text, keep, None)));
            }
            done.call((Retained::as_ptr(&url) as *mut NSURL,));
        }

        #[unsafe(method(downloadDidFinish:))]
        fn download_finished(&self, download: &WKDownload) {
            dispatch(Event::Download(download as *const WKDownload as usize, Download::Finished));
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn download_failed(&self, download: &WKDownload, _error: &NSError, resume: Option<&NSData>) {
            dispatch(Event::Download(download as *const WKDownload as usize, Download::Failed(resume.map(|d| d.to_vec()))));
        }
    }

    unsafe impl WKUIDelegate for Handler {
        // target=_blank and window.open become tabs.
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(&self, web: &WKWebView, config: &WKWebViewConfiguration, action: &WKNavigationAction, _features: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            let target = target_of(action);
            if leaves_extension(web, &target) {
                dispatch(Event::Open { url: target, background: false });
                None
            } else if !by_user(action) && !is_extension(web) {
                dispatch(Event::PopupBlocked(ptr(web), target));
                None
            } else {
                app::popup_tab(ptr(web), config)
            }
        }

        #[unsafe(method(webViewDidClose:))]
        fn did_close(&self, web: &WKWebView) {
            dispatch(Event::Closed(ptr(web)));
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_alert(&self, web: &WKWebView, message: &NSString, frame: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            let done = done.copy();
            page_dialog(web, frame, message, None, &["OK"], move |_| done.call(()));
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_confirm(&self, web: &WKWebView, message: &NSString, frame: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let done = done.copy();
            page_dialog(web, frame, message, None, &["OK", "Cancel"], move |a| done.call((Bool::new(a.button == 0),)));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn js_prompt(&self, web: &WKWebView, message: &NSString, default_text: Option<&NSString>, frame: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSString)>) {
            // Tests answer without a dialog.
            if let Ok(v) = std::env::var("DIM_TEST_PROMPT") {
                return done.call((Retained::as_ptr(&NSString::from_str(&v)) as *mut _,));
            }
            let done = done.copy();
            let field = Some(default_text.map(|t| t.to_string()).unwrap_or_default());
            page_dialog(web, frame, message, field, &["OK", "Cancel"], move |a| {
                let text = NSString::from_str(&a.text);
                done.call((if a.button == 0 { Retained::as_ptr(&text) as *mut _ } else { std::ptr::null_mut() },))
            });
        }

        // onbeforeunload. Not public on the Mac: without it, pages with
        // unsaved changes are left without a question.
        #[unsafe(method(_webView:runBeforeUnloadConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_leave(&self, web: &WKWebView, _message: &NSString, frame: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let done = done.copy();
            let (host, _) = says(web, frame);
            app::bring_to_front(ptr(web));
            // Always asked and always the same words: a page cannot use it
            // to say something, and the user can always leave.
            let q = Question { title: "Leave this page?".into(), text: "What you typed here may not be saved.".into(), buttons: &["Leave", "Stay"], field: None, mute: false };
            let id = ptr(web);
            dialogs::ask(self.mtm(), id, &host, web.window(), q, move |a| {
                done.call((Bool::new(a.button == 0),));
                if a.button > 0 {
                    dispatch(Event::Stayed(id));
                }
            });
        }

        // Camera and microphone.
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media_permission(&self, web: &WKWebView, origin: &WKSecurityOrigin, _frame: &WKFrameInfo, kind: WKMediaCaptureType, decide: &DynBlock<dyn Fn(WKPermissionDecision)>) {
            let what: &[&str] = if kind == WKMediaCaptureType::Camera {
                &["camera"]
            } else if kind == WKMediaCaptureType::Microphone {
                &["microphone"]
            } else {
                &["camera", "microphone"]
            };
            let allowed = site_permission(web, &origin_text(origin), what);
            decide.call((if allowed { WKPermissionDecision::Grant } else { WKPermissionDecision::Deny },));
        }

        // Location. WebKit has no public hook for this one on the Mac.
        #[unsafe(method(_webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn location_permission(&self, web: &WKWebView, origin: &WKSecurityOrigin, _frame: &WKFrameInfo, decide: &DynBlock<dyn Fn(WKPermissionDecision)>) {
            let allowed = site_permission(web, &origin_text(origin), &["location"]);
            decide.call((if allowed { WKPermissionDecision::Grant } else { WKPermissionDecision::Deny },));
        }

        // <input type="file">
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(&self, _web: &WKWebView, params: &WKOpenPanelParameters, _frame: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            if let Ok(path) = std::env::var("DIM_TEST_UPLOAD") {
                let urls = NSArray::from_retained_slice(&[NSURL::fileURLWithPath(&NSString::from_str(&path))]);
                done.call((Retained::as_ptr(&urls) as *mut _,));
                return;
            }
            let panel = NSOpenPanel::openPanel(self.mtm());
            unsafe {
                panel.setAllowsMultipleSelection(params.allowsMultipleSelection());
                panel.setCanChooseDirectories(params.allowsDirectories());
            }
            panel.setCanChooseFiles(true);
            if panel.runModal() == NSModalResponseOK {
                let urls = panel.URLs();
                done.call((Retained::as_ptr(&urls) as *mut _,));
            } else {
                done.call((std::ptr::null_mut(),));
            }
        }
    }
);

impl Handler {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

define_class!(
    // SAFETY: NSObject allows subclassing; Gone has no Drop and no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DimGone"]
    /// Answers for the pages of closed tabs: they go nowhere any more. With no
    /// one to ask, WebKit hands an address it does not know, as those of Dim's
    /// own pages, to macOS, which then looks for an app to open it with.
    struct Gone;

    unsafe impl NSObjectProtocol for Gone {}

    unsafe impl WKNavigationDelegate for Gone {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(&self, _web: &WKWebView, _action: &WKNavigationAction, decision: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            decision.call((WKNavigationActionPolicy::Cancel,));
        }
    }
);

/// The tab of this page is closed: nothing it still asks for is let through.
pub fn let_go(web: &WKWebView) {
    // (A web view does not keep its delegate alive.)
    thread_local!(static GONE: std::cell::OnceCell<Retained<Gone>> = const { std::cell::OnceCell::new() });
    GONE.with(|g| {
        let gone = g.get_or_init(|| unsafe { msg_send![Gone::alloc(web.mtm()), init] });
        unsafe { web.setNavigationDelegate(Some(ProtocolObject::from_ref(&**gone))) };
    });
}
