//! Local control socket: `dim <url>` hands URLs to a running Dim, and
//! `dimctl` can inspect and drive the browser (handy for scripting and for
//! Dim's own end-to-end tests).
//!
//! Protocol: one request line per connection, one JSON line back.

use crate::ui::{Action, dispatch};
use cef::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

pub fn socket_path() -> PathBuf {
    crate::store::data_dir().join("dim.sock")
}

/// Send one request to a running Dim. `None` if none is listening.
pub fn request(line: &str) -> Option<String> {
    let mut s = UnixStream::connect(socket_path()).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(20))).ok()?;
    writeln!(s, "{line}").ok()?;
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply).ok()?;
    Some(reply.trim_end().to_string())
}

type Pending = Arc<Mutex<Option<(String, mpsc::Sender<String>)>>>;

wrap_task! {
    struct ControlTask {
        pending: Pending,
    }

    impl Task {
        fn execute(&self) {
            if let Some((req, reply)) = self.pending.lock().ok().and_then(|mut p| p.take()) {
                dispatch(Action::Control { req, reply });
            }
        }
    }
}

pub fn serve() {
    let path = socket_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        eprintln!("dim: could not open control socket at {}", path.display());
        return;
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    std::thread::Builder::new()
        .name("dim-control".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                handle(stream);
            }
        })
        .ok();
}

fn handle(mut stream: UnixStream) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let pending: Pending = Arc::new(Mutex::new(Some((line.trim().to_string(), tx))));
    let mut task = ControlTask::new(pending);
    post_task(ThreadId::UI, Some(&mut task));
    let reply = rx
        .recv_timeout(Duration::from_secs(15))
        .unwrap_or_else(|_| r#"{"ok":false,"error":"timeout"}"#.to_string());
    let _ = writeln!(stream, "{reply}");
}

pub fn remove_socket() {
    let _ = std::fs::remove_file(socket_path());
}
