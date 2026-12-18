//! Docked DevTools.
//!
//! CEF only allows its built-in DevTools as a separate Chrome-style window.
//! Instead, Dim loads Chromium's own DevTools frontend
//! (devtools://devtools/bundled/devtools_app.html) in an ordinary view beside the
//! page and connects it to that tab over a WebSocket that Dim serves itself:
//!
//!   frontend ⇄ ws://127.0.0.1:<random port>/dim/<random token> ⇄ Dim ⇄ CEF
//!   in-process DevTools protocol (BrowserHost::send_dev_tools_message)
//!
//! Each session needs its own unguessable token, and the server only ever
//! talks to the one inspected tab — unlike `--remote-debugging-port`, which
//! would expose every tab to any local process.

use crate::ui::{Action, dispatch};
use cef::*;
use std::{
    collections::HashMap,
    io::{ErrorKind, Read},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::Duration,
};
use tungstenite::{
    Message, accept_hdr,
    handshake::server::{ErrorResponse, Request, Response},
    http::StatusCode,
};

/// Ids at or above this are Dim's own protocol calls, not the frontend's.
pub const OWN_ID_BASE: i64 = 1 << 30;

pub enum Event {
    Connected(u32),
    ToPage(u32, String),
    Disconnected(u32),
}

#[derive(Default)]
struct Shared {
    /// token -> tab
    sessions: HashMap<String, u32>,
    /// tab -> sender into that tab's WebSocket thread
    outbox: HashMap<u32, mpsc::Sender<String>>,
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn port() -> Option<u16> {
    static PORT: OnceLock<Option<u16>> = OnceLock::new();
    *PORT.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::Builder::new()
            .name("dim-devtools".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    std::thread::spawn(move || serve(stream));
                }
            })
            .ok()?;
        Some(port)
    })
}

fn token() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut bytes);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// URL of a DevTools frontend wired to `tab` (registers a fresh session).
pub fn frontend_url(tab: u32) -> Option<String> {
    let port = port()?;
    let token = token();
    let mut s = shared().lock().ok()?;
    s.sessions.retain(|_, t| *t != tab);
    s.sessions.insert(token.clone(), tab);
    Some(format!(
        "devtools://devtools/bundled/devtools_app.html?ws=127.0.0.1:{port}/dim/{token}&panel=elements"
    ))
}

/// Deliver a protocol message from the page to the tab's frontend.
pub fn to_frontend(tab: u32, message: String) {
    if let Some(tx) = shared().lock().ok().and_then(|s| s.outbox.get(&tab).cloned()) {
        let _ = tx.send(message);
    }
}

/// End a tab's session (its WebSocket thread exits).
pub fn forget(tab: u32) {
    if let Ok(mut s) = shared().lock() {
        s.sessions.retain(|_, t| *t != tab);
        s.outbox.remove(&tab);
    }
}

type Pending = Arc<Mutex<Option<Event>>>;

wrap_task! {
    struct BridgeTask {
        event: Pending,
    }

    impl Task {
        fn execute(&self) {
            if let Some(e) = self.event.lock().ok().and_then(|mut e| e.take()) {
                dispatch(Action::DevTools(e));
            }
        }
    }
}

fn post(event: Event) {
    let mut task = BridgeTask::new(Arc::new(Mutex::new(Some(event))));
    post_task(ThreadId::UI, Some(&mut task));
}

fn debug() -> bool {
    crate::ui::debug_enabled()
}

fn serve(stream: TcpStream) {
    let mut tab = None;
    let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let token = req.uri().path().strip_prefix("/dim/").unwrap_or("");
        match shared().lock().ok().and_then(|s| s.sessions.get(token).copied()) {
            Some(t) => {
                tab = Some(t);
                Ok(resp)
            }
            None => {
                let mut deny = ErrorResponse::new(Some("forbidden".into()));
                *deny.status_mut() = StatusCode::FORBIDDEN;
                Err(deny)
            }
        }
    };
    let mut ws = match accept_hdr(stream, check) {
        Ok(ws) => ws,
        Err(e) => {
            if debug() {
                eprintln!("[dim] devtools handshake failed: {e}");
            }
            return;
        }
    };
    let Some(tab) = tab else { return };
    if debug() {
        eprintln!("[dim] devtools ws open for tab {tab}");
    }
    let (tx, rx) = mpsc::channel::<String>();
    if let Ok(mut s) = shared().lock() {
        s.outbox.insert(tab, tx);
    }
    // One thread polls both directions (tungstenite sockets can't be
    // split). The poll interval adapts: 1 ms while messages are flowing,
    // backing off to 25 ms when DevTools sits idle, so an open panel doesn't
    // wake the CPU 250 times a second.
    let mut idle_rounds = 0u32;
    let mut timeout_ms = 0u64;
    post(Event::Connected(tab));
    'conn: loop {
        let want = match idle_rounds {
            0..=200 => 1,
            201..=600 => 5,
            _ => 25,
        };
        if want != timeout_ms {
            timeout_ms = want;
            let _ = ws.get_mut().set_read_timeout(Some(Duration::from_millis(timeout_ms)));
        }
        let mut active = false;
        match ws.read() {
            Ok(Message::Text(t)) => {
                post(Event::ToPage(tab, t.to_string()));
                active = true;
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => {
                if debug() {
                    eprintln!("[dim] devtools ws read error: {e}");
                }
                break;
            }
        }
        loop {
            match rx.try_recv() {
                Ok(m) => {
                    active = true;
                    if ws.send(Message::Text(m.into())).is_err() {
                        break 'conn;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break 'conn,
            }
        }
        idle_rounds = if active { 0 } else { idle_rounds.saturating_add(1) };
    }
    let _ = ws.close(None);
    if debug() {
        eprintln!("[dim] devtools ws closed for tab {tab}");
    }
    post(Event::Disconnected(tab));
}

wrap_dev_tools_message_observer! {
    pub struct PageObserver {
        tab: u32,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> ::std::os::raw::c_int {
            let Some(text) = message.and_then(|m| std::str::from_utf8(m).ok()) else { return 1 };
            // Replies to Dim's own calls stay in Dim.
            if let Some(id) = reply_id(text).filter(|id| *id >= OWN_ID_BASE) {
                dispatch(Action::DevToolsReply { tab: self.tab, id, json: text.to_string() });
                return 1;
            }
            to_frontend(self.tab, text.to_string());
            1
        }
    }
}

/// Cheap `"id":N` extraction without parsing large payloads.
fn reply_id(text: &str) -> Option<i64> {
    let head = &text[..text.len().min(64)];
    let i = head.find("\"id\":")? + 5;
    let digits: String = head[i..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reply_ids() {
        assert_eq!(super::reply_id(r#"{"id":1073741825,"result":{}}"#), Some(1073741825));
        assert_eq!(super::reply_id(r#"{"method":"DOM.updated","params":{}}"#), None);
    }
}
