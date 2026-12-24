//! Control socket for `dimctl`: one request line in, one JSON line out.
//! Used for testing without touching the keyboard or mouse.
//!
//! It can run script in the active tab, so it is off unless Dim is started
//! with DIM_TEST or DIM_ALLOW_CONTROL set, and always off in the everyday
//! profile (`store::no_tests_on_everyday_profile`).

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
    if std::env::var_os("DIM_TEST").is_none() && std::env::var_os("DIM_ALLOW_CONTROL").is_none() {
        return;
    }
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
