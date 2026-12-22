//! Desktop programs that extensions talk to, the way Chrome does it: the
//! program describes itself in a small file, which lists the extensions it
//! accepts, and then exchanges length-prefixed JSON over stdin and stdout.

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::*;
use objc2_web_kit::*;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};

/// Chrome's own limit for a message from a program.
const MAX: usize = 1024 * 1024;

struct Link {
    port: Retained<WKWebExtensionMessagePort>,
    /// The extension it belongs to.
    owner: usize,
    /// Dropping it closes the program's input, which tells it to quit.
    _input: Sender<Vec<u8>>,
}

thread_local! {
    static LINKS: RefCell<HashMap<u32, Link>> = RefCell::new(HashMap::new());
}

#[link(name = "System")]
unsafe extern "C" {
    fn CC_SHA256(data: *const u8, len: u32, out: *mut u8) -> *mut u8;
}

/// The extension's Chrome identity, which follows from the public key in its
/// manifest. Extensions without one have none.
fn identity(ctx: &WKWebExtensionContext) -> Option<String> {
    let manifest = unsafe { ctx.webExtension().manifest() };
    let key = manifest.objectForKey(ns_string!("key"))?.downcast::<NSString>().ok()?;
    id_of_key(&key.to_string())
}

/// The Chrome id that a manifest's `key` stands for.
pub fn id_of_key(key: &str) -> Option<String> {
    let bytes = NSData::initWithBase64EncodedString_options(NSData::alloc(), &NSString::from_str(key), NSDataBase64DecodingOptions(0))?.to_vec();
    Some(id_of(&bytes))
}

pub fn id_of(key: &[u8]) -> String {
    let mut hash = [0u8; 32];
    unsafe { CC_SHA256(key.as_ptr(), key.len() as u32, hash.as_mut_ptr()) };
    hash[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

fn allowed(manifest: &Value, name: &str, origin: &str) -> Option<PathBuf> {
    let listed = manifest["allowed_origins"].as_array()?.iter().any(|o| o.as_str() == Some(origin));
    let path = PathBuf::from(manifest["path"].as_str()?);
    (manifest["name"].as_str() == Some(name) && manifest["type"].as_str() == Some("stdio") && listed && path.is_absolute()).then_some(path)
}

fn find(name: &str, origin: &str) -> Option<PathBuf> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_') {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let dirs = if std::env::var_os("DIM_TEST").is_some() {
        vec![PathBuf::from(std::env::var_os("DIM_TEST_HOSTS")?)]
    } else {
        vec![
            home.join("Library/Application Support/Google/Chrome/NativeMessagingHosts"),
            home.join("Library/Application Support/Chromium/NativeMessagingHosts"),
            PathBuf::from("/Library/Google/Chrome/NativeMessagingHosts"),
            PathBuf::from("/Library/Application Support/Chromium/NativeMessagingHosts"),
        ]
    };
    dirs.iter().find_map(|d| {
        let text = std::fs::read(d.join(format!("{name}.json"))).ok()?;
        allowed(&serde_json::from_slice(&text).ok()?, name, origin)
    })
}

fn read_frame(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).ok()?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX {
        return None;
    }
    let mut body = vec![0u8; len];
    from.read_exact(&mut body).ok()?;
    Some(body)
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_ne_bytes().to_vec();
    out.extend_from_slice(body);
    out
}

/// Start the program called `name` and join it to `port`. False when there is
/// no such program or it does not accept this extension.
pub fn connect(name: &str, port: Retained<WKWebExtensionMessagePort>, ctx: &WKWebExtensionContext) -> bool {
    let Some(origin) = identity(ctx).map(|id| format!("chrome-extension://{id}/")) else { return false };
    let Some(path) = find(name, &origin) else { return false };
    let child = Command::new(&path).arg(&origin).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else { return false };
    let id = child.id();
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else { return false };
    let (input, queue) = channel::<Vec<u8>>();
    // Its own thread, so a slow program never holds up the browser.
    std::thread::spawn(move || {
        while let Ok(message) = queue.recv() {
            if stdin.write_all(&frame(&message)).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        while let Some(body) = read_frame(&mut stdout) {
            dispatch2::DispatchQueue::main().exec_async(move || receive(id, &body));
        }
        dispatch2::DispatchQueue::main().exec_async(move || close(id));
        drop(stdout);
        let _ = child.wait();
    });
    let send = input.clone();
    // The block holds the sender too, so closing also clears the block.
    let on_message = RcBlock::new(move |message: *mut AnyObject, _: *mut NSError| {
        let Some(message) = (unsafe { message.as_ref() }) else { return };
        if unsafe { NSJSONSerialization::isValidJSONObject(message) } {
            if let Ok(data) = unsafe { NSJSONSerialization::dataWithJSONObject_options_error(message, NSJSONWritingOptions(0)) } {
                let _ = send.send(data.to_vec());
            }
        }
    });
    let on_close = RcBlock::new(move |_: *mut NSError| {
        // Later: the port must not lose its handlers while calling one.
        dispatch2::DispatchQueue::main().exec_async(move || close(id));
    });
    unsafe {
        port.setMessageHandler(Some(&on_message));
        port.setDisconnectHandler(Some(&on_close));
    }
    sweep();
    LINKS.with_borrow_mut(|l| l.insert(id, Link { port, owner: ctx as *const _ as usize, _input: input }));
    true
}

fn receive(id: u32, body: &[u8]) {
    let Some(port) = LINKS.with_borrow(|l| l.get(&id).map(|l| l.port.clone())) else { return };
    let data = NSData::with_bytes(body);
    if let Ok(message) = unsafe { NSJSONSerialization::JSONObjectWithData_options_error(&data, NSJSONReadingOptions(0)) } {
        unsafe { port.sendMessage_completionHandler(Some(&message), None) };
    }
}

/// Hang up everything an extension has open: when it is switched off, and
/// when its background starts anew. WebKit reports neither.
pub fn close_all(ctx: &WKWebExtensionContext) {
    let owner = ctx as *const _ as usize;
    let ids: Vec<u32> = LINKS.with_borrow(|l| l.iter().filter(|(_, l)| l.owner == owner).map(|(id, _)| *id).collect());
    ids.into_iter().for_each(close);
}

/// Close links whose other end is gone without a word.
fn sweep() {
    let ids: Vec<u32> = LINKS.with_borrow(|l| l.iter().filter(|(_, l)| unsafe { l.port.isDisconnected() }).map(|(id, _)| *id).collect());
    ids.into_iter().for_each(close);
}

fn close(id: u32) {
    let Some(link) = LINKS.with_borrow_mut(|l| l.remove(&id)) else { return };
    unsafe {
        link.port.setMessageHandler(None);
        link.port.setDisconnectHandler(None);
        if !link.port.isDisconnected() {
            link.port.disconnect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_listed_extensions() {
        let m = json!({"name": "com.a.b", "type": "stdio", "path": "/x/y", "allowed_origins": ["chrome-extension://abc/"]});
        assert_eq!(allowed(&m, "com.a.b", "chrome-extension://abc/"), Some(PathBuf::from("/x/y")));
        assert_eq!(allowed(&m, "com.a.b", "chrome-extension://abd/"), None);
        assert_eq!(allowed(&m, "com.a.c", "chrome-extension://abc/"), None);
        assert_eq!(find("../evil", "chrome-extension://abc/"), None);
    }

    #[test]
    fn frames() {
        let f = frame(b"{\"a\":1}");
        assert_eq!(read_frame(&mut &f[..]).unwrap(), b"{\"a\":1}");
        assert!(read_frame(&mut &f[..6]).is_none());
        assert!(read_frame(&mut &u32::MAX.to_ne_bytes()[..]).is_none());
        // SHA-256 of nothing starts e3b0c442.
        assert!(id_of(b"").starts_with("odlameec"));
    }
}
