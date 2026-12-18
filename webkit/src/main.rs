//! Dim on WebKit: the same browser shell, written in Rust, drawn with
//! macOS's native toolkit and rendering pages with the system web engine.
#![allow(unused_unsafe, dead_code)]

#[path = "../../src/commands.rs"]
mod commands;
#[path = "../../src/fuzzy.rs"]
mod fuzzy;
#[path = "../../src/omnibox.rs"]
mod omnibox;
#[path = "../../src/palette.rs"]
mod palette;
#[path = "../../src/store.rs"]
mod store;

mod app;
mod blocker;
mod control;
mod ext;
mod handler;
mod menu;
mod views;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

fn main() {
    let t0 = std::time::Instant::now();
    if std::env::args().any(|a| a == "--version") {
        println!("Dim (WebKit prototype) {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Keep this variant's data apart from the Chromium build's.
    if std::env::var_os("DIM_DATA_DIR").is_none() {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("DIM_DATA_DIR", home.join("Library/Application Support/DimWebKit")) };
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app::start(mtm, &app, t0);
    app.run();
}
