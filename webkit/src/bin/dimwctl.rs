//! dimwctl — send one request to a running Dim (WebKit) and print the reply.
//!
//!   dimwctl state
//!   dimwctl open <url>
//!   dimwctl cmd <name>
//!   dimwctl eval <js expression>
//!
//! The socket is `$DIM_DATA_DIR/dim.sock`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: dimwctl <verb> [args]");
        std::process::exit(2);
    }
    let dir = std::env::var_os("DIM_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Library/Application Support/DimWebKit")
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
            eprintln!("dimwctl: Dim is not running ({e})");
            std::process::exit(1);
        }
    }
}
