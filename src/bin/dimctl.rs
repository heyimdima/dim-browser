//! dimctl — send one request to a running Dim and print the reply.
//! Dim only listens when started with DIM_TEST or DIM_ALLOW_CONTROL set.
//!
//!   dimctl state
//!   dimctl open <url>
//!   dimctl cmd <name>
//!   dimctl eval <js expression>
//!
//! The socket is `$DIM_DATA_DIR/dim.sock`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: dimctl <verb> [args]");
        std::process::exit(2);
    }
    let dir = std::env::var_os("DIM_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Library/Application Support/Dim")
    });
    let reply = UnixStream::connect(dir.join("dim.sock")).and_then(|mut s| {
        s.set_read_timeout(Some(Duration::from_secs(20)))?;
        writeln!(s, "{}", args.join(" "))?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line)?;
        Ok(line)
    });
    match reply {
        Ok(line) => {
            println!("{}", line.trim_end());
            std::process::exit(line.contains("\"ok\":false") as i32);
        }
        Err(e) => {
            eprintln!("dimctl: Dim is not listening ({e})");
            std::process::exit(1);
        }
    }
}
