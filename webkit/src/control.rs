//! Control socket, same line protocol as the Chromium build's `dimctl`:
//! one request line in, one JSON line out. Used for testing without
//! touching the keyboard or mouse.

use crate::app::{Event, dispatch};
use dispatch2::DispatchQueue;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::{UnixListener, UnixStream}},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

pub fn socket_path() -> PathBuf {
    crate::store::data_dir().join("dim.sock")
}

pub fn serve() {
    let path = socket_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        eprintln!("dimw: could not open control socket at {}", path.display());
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
    let req = line.trim().to_string();
    DispatchQueue::main().exec_async(move || dispatch(Event::Control(req, tx)));
    let reply = rx
        .recv_timeout(Duration::from_secs(15))
        .unwrap_or_else(|_| r#"{"ok":false,"error":"timeout"}"#.to_string());
    let _ = writeln!(stream, "{reply}");
}

pub fn remove_socket() {
    let _ = std::fs::remove_file(socket_path());
}
