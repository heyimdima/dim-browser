//! Dim — a fast, keyboard-first browser. Rust shell, Chromium engine (CEF).

mod commands;
mod control;
mod devtools;
mod fuzzy;
mod handlers;
#[cfg(target_os = "macos")]
mod mac;
mod omnibox;
mod palette;
mod store;
mod theme;
mod ui;
mod update;

use cef::{args::Args, *};

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("Dim {}", update::VERSION);
        return;
    }
    // Single instance: `dim <url>` while Dim is running opens the URL there.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if !argv.iter().any(|a| a.starts_with("--type=")) {
        let urls: Vec<&String> = argv.iter().filter(|a| !a.starts_with('-')).collect();
        if control::request("state").is_some() {
            for u in &urls {
                control::request(&format!("open {u}"));
            }
            if urls.is_empty() {
                control::request("focus");
            }
            return;
        }
    }

    #[cfg(target_os = "macos")]
    let _loader = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), false);
        assert!(loader.load(), "failed to load the Chromium Embedded Framework");
        loader
    };
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    #[cfg(target_os = "macos")]
    mac::setup_application();

    let args = Args::new();
    let cmd_line = args.as_cmd_line().expect("command line");
    let is_browser = cmd_line.has_switch(Some(&CefString::from("type"))) != 1;
    let code = execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    if !is_browser {
        std::process::exit(code);
    }

    let data = store::data_dir();
    let profile = data.join("Profile");
    let _ = std::fs::create_dir_all(&profile);
    let settings = Settings {
        no_sandbox: 0,
        root_cache_path: CefString::from(data.to_string_lossy().as_ref()),
        cache_path: CefString::from(profile.to_string_lossy().as_ref()),
        persist_session_cookies: 1,
        background_color: theme::BG,
        keychain_service_name: CefString::from("Dim Safe Storage"),
        keychain_account_name: CefString::from("Dim"),
        log_severity: LogSeverity::WARNING,
        ..Default::default()
    };

    let mut app = handlers::DimApp::new();
    assert_eq!(
        initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()),
        1,
        "CEF failed to initialize (is another Dim already running with this profile?)"
    );

    #[cfg(target_os = "macos")]
    mac::setup_menu();
    control::serve();

    run_message_loop();
    shutdown();
}
