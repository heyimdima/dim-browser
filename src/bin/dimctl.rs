//! dimctl — talk to a running Dim.
//!
//!   dimctl state                 # JSON: tabs, palette, status, window
//!   dimctl open <url>            # open in a new tab (open-bg for background)
//!   dimctl cmd <name>            # reload, new-tab, devtools, select-tab-2, ...
//!   dimctl key <spec>            # cmd+t, ctrl+tab, enter, esc, down  (debug)
//!   dimctl type <text>           # type into whatever has focus      (debug)
//!   dimctl click <x> <y>         # click at window coordinates        (debug)
//!   dimctl eval <js>             # run JS in the active tab           (debug)
//!   dimctl console               # recent console output
//!   dimctl wait [secs]           # wait until no tab is loading
//!   dimctl shot <file.png>       # screenshot of the Dim window (macOS)

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, Instant},
};

fn socket() -> PathBuf {
    if let Some(d) = std::env::var_os("DIM_DATA_DIR") {
        return PathBuf::from(d).join("dim.sock");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Dim/dim.sock")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("dim/dim.sock")
    }
}

fn request(line: &str) -> Result<String, String> {
    let mut s = UnixStream::connect(socket()).map_err(|e| format!("Dim is not running ({e})"))?;
    s.set_read_timeout(Some(Duration::from_secs(20))).ok();
    writeln!(s, "{line}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply).map_err(|e| e.to_string())?;
    Ok(reply.trim_end().to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(verb) = args.first().map(String::as_str) else {
        eprintln!("usage: dimctl <state|open|cmd|key|type|click|eval|console|wait|shot> [args]");
        std::process::exit(2);
    };
    let result = match verb {
        "wait" => wait(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(15.0)),
        "shot" => shot(args.get(1).map(String::as_str).unwrap_or("dim.png")),
        _ => request(&args.join(" ")),
    };
    match result {
        Ok(out) => {
            let failed = out.contains("\"ok\":false");
            println!("{out}");
            std::process::exit(failed as i32);
        }
        Err(e) => {
            eprintln!("dimctl: {e}");
            std::process::exit(1);
        }
    }
}

fn state() -> Result<serde_json::Value, String> {
    serde_json::from_str(&request("state")?).map_err(|e| e.to_string())
}

fn wait(secs: f64) -> Result<String, String> {
    let start = Instant::now();
    // Give a just-issued navigation a moment to start.
    std::thread::sleep(Duration::from_millis(250));
    loop {
        let s = state()?;
        let loading = s["tabs"]
            .as_array()
            .map(|t| t.iter().any(|t| t["active"] == true && t["loading"] == true))
            .unwrap_or(false);
        if !loading {
            return Ok(r#"{"ok":true}"#.into());
        }
        if start.elapsed().as_secs_f64() > secs {
            return Ok(r#"{"ok":false,"error":"still loading"}"#.into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn shot(path: &str) -> Result<String, String> {
    let s = state()?;
    let b = &s["window"]["bounds"];
    let rect = format!(
        "{},{},{},{}",
        b["x"].as_i64().unwrap_or(0),
        b["y"].as_i64().unwrap_or(0),
        b["width"].as_i64().unwrap_or(0),
        b["height"].as_i64().unwrap_or(0)
    );
    let ok = std::process::Command::new("screencapture")
        .args(["-x", &format!("-R{rect}"), path])
        .status()
        .map_err(|e| e.to_string())?
        .success();
    Ok(format!(r#"{{"ok":{ok},"file":"{path}"}}"#))
}
