//! Dim: a browser shell written in Rust, drawn with macOS's native toolkit
//! (AppKit) and rendering pages with the system web engine (WebKit).
#![allow(unused_unsafe, dead_code)]

mod app;
mod blocker;
mod bridge;
mod commands;
mod control;
mod ext;
mod fuzzy;
mod glide;
mod handler;
mod ink;
mod host;
mod menu;
mod native;
mod omnibox;
mod pages;
mod palette;
mod perms;
mod settings;
mod store;
mod updater;
mod views;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

fn main() {
    let t0 = std::time::Instant::now();
    if std::env::args().any(|a| a == "--version") {
        println!("Dim {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app::start(mtm, &app, t0);
    app.run();
}
