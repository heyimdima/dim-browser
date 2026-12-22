//! Answers for extensions that talk to their companion app. In Safari those
//! messages reach the app the extension came with; Dim stands in for it and
//! answers the few that only need the Mac itself. 1Password asks one of
//! these right after unlocking and locks again when nobody answers.

use block2::{DynBlock, RcBlock};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::{WKWebExtensionContext, WKWebExtensionMessagePort};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::ffi::c_void;

thread_local! {
    /// Open connections. Letting go of one disconnects it.
    static PORTS: RefCell<Vec<Retained<WKWebExtensionMessagePort>>> = const { RefCell::new(Vec::new()) };
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
    fn CGSessionCopyCurrentDictionary() -> *mut NSDictionary<NSString, AnyObject>;
}

type Callback = extern "C" fn(*mut c_void, *mut c_void, *const c_void, *const c_void, *const c_void);

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFNotificationCenterGetDistributedCenter() -> *mut c_void;
    fn CFNotificationCenterAddObserver(center: *mut c_void, observer: *const c_void, callback: Callback, name: *const NSString, object: *const c_void, behavior: isize);
}

/// Seconds since the keyboard, mouse or trackpad was last used.
fn idle_seconds() -> f64 {
    // The whole login session (0), any kind of input (!0).
    unsafe { CGEventSourceSecondsSinceLastEventType(0, !0) }
}

fn screen_locked() -> bool {
    // No session at all means nobody is at the screen.
    let Some(session) = (unsafe { Retained::from_raw(CGSessionCopyCurrentDictionary()) }) else { return true };
    session
        .objectForKey(ns_string!("CGSSessionScreenIsLocked"))
        .and_then(|v| v.downcast::<NSNumber>().ok())
        .map(|n| n.as_bool())
        .unwrap_or(false)
}

fn status(idle: f64, locked: bool, max: f64) -> &'static str {
    if locked {
        "locked"
    } else if idle >= max {
        "idle"
    } else {
        "active"
    }
}

fn answer(message: &Value) -> Result<Value, String> {
    let name = message["name"].as_str().unwrap_or_default();
    let data: Value = message["data"].as_str().and_then(|d| serde_json::from_str(d).ok()).unwrap_or(Value::Null);
    match name {
        "query-active-status" => {
            let max = data["maximumIdleTimeInSeconds"].as_f64().ok_or("no idle time given")?;
            Ok(json!(status(idle_seconds(), screen_locked(), max)))
        }
        "request-os-version" => {
            let v = NSProcessInfo::processInfo().operatingSystemVersion();
            Ok(json!(format!("{}.{}.{}", v.majorVersion, v.minorVersion, v.patchVersion)))
        }
        "copy-to-clipboard" => {
            let text = data["value"].as_str().ok_or("nothing to copy")?;
            // Tests must not replace what the user has copied.
            let board = if std::env::var_os("DIM_TEST").is_some() {
                NSPasteboard::pasteboardWithName(ns_string!("dim-test"))
            } else {
                NSPasteboard::generalPasteboard()
            };
            board.clearContents();
            let copied = board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
            if data["concealed"].as_bool() == Some(true) {
                // Asks clipboard managers not to keep it.
                board.setString_forType(ns_string!(""), ns_string!("org.nspasteboard.ConcealedType"));
            }
            if copied { Ok(json!(true)) } else { Err("could not copy".into()) }
        }
        "save-download" => {
            let bytes = data["base64Blob"].as_str().and_then(|b| NSData::initWithBase64EncodedString_options(NSData::alloc(), &NSString::from_str(b), NSDataBase64DecodingOptions(0)));
            let path = crate::app::download_target(data["filename"].as_str().unwrap_or("download"));
            std::fs::write(&path, bytes.ok_or("nothing to save")?.to_vec()).map_err(|e| e.to_string())?;
            // Marked as downloaded, so macOS checks it when it is opened.
            let _ = std::process::Command::new("/usr/bin/xattr").args(["-w", "com.apple.quarantine", "0081;00000000;Dim;"]).arg(&path).status();
            let shown = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            crate::app::dispatch(crate::app::Event::Notice(format!("saved {shown} to Downloads")));
            Ok(json!(true))
        }
        "show-notification" => {
            let parts = [data["title"].as_str().unwrap_or(""), data["message"].as_str().unwrap_or("")];
            let text: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
            crate::app::dispatch(crate::app::Event::Notice(text.join(" — ")));
            Ok(json!(true))
        }
        _ => Err("Dim does not support this message".into()),
    }
}

fn error(text: &str) -> Retained<NSError> {
    let info = NSDictionary::<NSString, AnyObject>::from_slices(&[unsafe { NSLocalizedDescriptionKey }], &[&*NSString::from_str(text) as &AnyObject]);
    unsafe { NSError::errorWithDomain_code_userInfo(ns_string!("Dim"), 1, Some(&info)) }
}

/// Safari ignores the app's name; extensions made for it leave it empty or
/// use this placeholder. Anything else names a program Dim cannot reach.
fn companion(app: Option<&NSString>) -> Result<(), Retained<NSError>> {
    let app = app.map(|a| a.to_string()).unwrap_or_default();
    if app.is_empty() || app == "application.id" { Ok(()) } else { Err(error(&format!("No such native application {app}"))) }
}

pub fn message(message: &AnyObject, app: Option<&NSString>, ctx: &WKWebExtensionContext, reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>) {
    let result = companion(app).and_then(|_| {
        let parsed = if unsafe { NSJSONSerialization::isValidJSONObject(message) } {
            unsafe { NSJSONSerialization::dataWithJSONObject_options_error(message, NSJSONWritingOptions(0)) }
                .ok()
                .and_then(|d| serde_json::from_slice(&d.to_vec()).ok())
        } else {
            None
        };
        let parsed = parsed.unwrap_or(Value::Null);
        if parsed["name"] == "background-started" {
            crate::host::close_all(ctx);
            return Ok(json!(true));
        }
        if parsed["name"] == "background-ready" || parsed["name"] == "background-failed" {
            // Later: this may stop the extension that is asking.
            if unsafe { ctx.uniqueIdentifier() }.to_string() == format!("dim-{}", crate::bridge::FOLDER) {
                let ready = parsed["name"] == "background-ready";
                dispatch2::DispatchQueue::main().exec_async(move || crate::app::dispatch(crate::app::Event::BridgeRan(ready)));
            }
            return Ok(json!(true));
        }
        answer(&parsed).map_err(|e| error(&e))
    });
    match result {
        Ok(Value::String(s)) => reply.call((Retained::as_ptr(&NSString::from_str(&s)) as *mut AnyObject, std::ptr::null_mut())),
        Ok(v) => reply.call((Retained::as_ptr(&NSNumber::new_bool(v == json!(true))) as *mut AnyObject, std::ptr::null_mut())),
        Err(e) => reply.call((std::ptr::null_mut(), Retained::as_ptr(&e) as *mut NSError)),
    }
}

pub fn connect(port: &WKWebExtensionMessagePort, ctx: &WKWebExtensionContext, done: &DynBlock<dyn Fn(*mut NSError)>) {
    let app = unsafe { port.applicationIdentifier() };
    if let Err(e) = companion(app.as_deref()) {
        let kept = unsafe { Retained::retain(port as *const _ as *mut WKWebExtensionMessagePort) };
        if let (Some(app), Some(port)) = (app, kept) {
            if crate::host::connect(&app.to_string(), port, ctx) {
                return done.call((std::ptr::null_mut(),));
            }
        }
        return done.call((Retained::as_ptr(&e) as *mut NSError,));
    }
    if let Some(port) = unsafe { Retained::retain(port as *const _ as *mut WKWebExtensionMessagePort) } {
        PORTS.with_borrow_mut(|ports| {
            ports.retain(|p| !unsafe { p.isDisconnected() });
            ports.push(port);
        });
    }
    done.call((std::ptr::null_mut(),));
}

/// Tell connected extensions to lock. Returns how many were told.
pub fn lock(reason: &str) -> usize {
    let ports = PORTS.with_borrow_mut(|ports| {
        ports.retain(|p| !unsafe { p.isDisconnected() });
        ports.clone()
    });
    let text = json!({"name": "lockMonitorNotification", "userInfo": {"message": {"type": reason}}}).to_string();
    let data = NSData::with_bytes(text.as_bytes());
    let Ok(message) = (unsafe { NSJSONSerialization::JSONObjectWithData_options_error(&data, NSJSONReadingOptions(0)) }) else { return 0 };
    for port in &ports {
        unsafe { port.sendMessage_completionHandler(Some(&message), None) };
    }
    ports.len()
}

extern "C" fn screen_did_lock(_: *mut c_void, _: *mut c_void, _: *const c_void, _: *const c_void, _: *const c_void) {
    lock("screenLocked");
}

/// Lock along with the Mac: when it sleeps and when its screen is locked.
pub fn watch() {
    let block = RcBlock::new(|_: std::ptr::NonNull<NSNotification>| {
        lock("deviceSleep");
    });
    unsafe {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let token = center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceWillSleepNotification), None, None, &block);
        // Kept for as long as Dim runs.
        std::mem::forget(token);
        // 4: deliver at once, also while Dim is in the background.
        CFNotificationCenterAddObserver(CFNotificationCenterGetDistributedCenter(), std::ptr::null(), screen_did_lock, ns_string!("com.apple.screenIsLocked"), std::ptr::null(), 4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity() {
        assert_eq!(status(5.0, false, 600.0), "active");
        assert_eq!(status(600.0, false, 600.0), "idle");
        assert_eq!(status(5.0, true, 600.0), "locked");
    }

    #[test]
    fn unknown_messages_fail() {
        assert!(answer(&json!({"name": "core", "data": "{}"})).is_err());
        assert!(answer(&json!({"name": "query-active-status"})).is_err());
        assert!(answer(&Value::Null).is_err());
    }
}
