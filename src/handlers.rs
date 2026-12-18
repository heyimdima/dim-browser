//! CEF callbacks. Handlers never touch UI state directly: they translate
//! Chromium events into `Action`s and hand them to the dispatcher, which keeps
//! all mutation on the UI thread in one place. The few callbacks that must
//! answer synchronously read small thread-local flags instead of the state.

use crate::{
    commands::{self, Command, shortcut},
    ui::{self, Action, PromptCallback, PromptRequest, dispatch},
};
use cef::*;

fn s(v: Option<&CefString>) -> String {
    v.map(CefString::to_string).unwrap_or_default()
}

fn us(v: &CefStringUserfree) -> String {
    CefString::from(v).to_string()
}

fn id(browser: &Option<&mut Browser>) -> i32 {
    browser.as_ref().map_or(-1, |b| b.identifier())
}

/// Read a CefStringList through the C API (cloning the Rust wrapper copies
/// the opaque handle and iterates as empty).
fn list(l: Option<&mut CefStringList>) -> Vec<String> {
    let Some(l) = l else { return Vec::new() };
    let raw: *mut cef::sys::_cef_string_list_t = l.into();
    let mut out = Vec::new();
    unsafe {
        let n = cef::sys::cef_string_list_size(raw);
        for i in 0..n {
            let mut v: cef::sys::cef_string_t = std::mem::zeroed();
            if cef::sys::cef_string_list_value(raw, i, &mut v) != 0 {
                out.push(CefString::from(&v as *const _).to_string());
                cef::sys::cef_string_utf16_clear(&mut v);
            }
        }
    }
    out
}

wrap_app! {
    pub struct DimApp;

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let is_browser = process_type.is_none_or(|p| p.to_string().is_empty());
            if let (true, Some(cl)) = (is_browser, command_line) {
                // Without a Developer ID signature every build has a new code
                // identity, so macOS would ask for the login password again
                // after each update — and Chromium's network stack blocks
                // until it's answered. Use Chromium's fixed cookie key instead
                // (as on Linux without a keyring); DIM_USE_KEYCHAIN=1 opts in
                // to the real keychain for signed builds.
                if std::env::var_os("DIM_USE_KEYCHAIN").is_none() {
                    cl.append_switch(Some(&CefString::from("use-mock-keychain")));
                }
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(DimBrowserProcessHandler::new())
        }
    }
}

wrap_browser_process_handler! {
    struct DimBrowserProcessHandler;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            dispatch(Action::Start);
        }

        fn default_client(&self) -> Option<Client> {
            Some(DimClient::new())
        }
    }
}

wrap_client! {
    pub struct DimClient;

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(DimDisplayHandler::new())
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(DimLifeSpanHandler::new())
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(DimLoadHandler::new())
        }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(DimKeyboardHandler::new())
        }
        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(DimFocusHandler::new())
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(DimDownloadHandler::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(DimRequestHandler::new())
        }
        fn find_handler(&self) -> Option<FindHandler> {
            Some(DimFindHandler::new())
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(DimContextMenuHandler::new())
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(DimPermissionHandler::new())
        }
    }
}

wrap_display_handler! {
    struct DimDisplayHandler;

    impl DisplayHandler {
        fn on_address_change(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                dispatch(Action::Address { browser: id(&browser), url: s(url) });
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            dispatch(Action::Title { browser: id(&browser), title: s(title) });
        }

        fn on_favicon_urlchange(&self, browser: Option<&mut Browser>, icon_urls: Option<&mut CefStringList>) {
            let bid = id(&browser);
            let urls = list(icon_urls);
            dispatch(Action::Favicon { browser: bid, urls });
        }

        fn on_fullscreen_mode_change(&self, browser: Option<&mut Browser>, fullscreen: ::std::os::raw::c_int) {
            dispatch(Action::Fullscreen { browser: id(&browser), on: fullscreen != 0 });
        }

        fn on_status_message(&self, browser: Option<&mut Browser>, value: Option<&CefString>) {
            dispatch(Action::Status { browser: id(&browser), text: s(value) });
        }

        fn on_loading_progress_change(&self, browser: Option<&mut Browser>, progress: f64) {
            dispatch(Action::Progress { browser: id(&browser), progress });
        }

        fn on_console_message(
            &self,
            browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            dispatch(Action::Console { browser: id(&browser), message: s(message) });
            0
        }
    }
}

wrap_load_handler! {
    struct DimLoadHandler;

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            can_go_back: ::std::os::raw::c_int,
            can_go_forward: ::std::os::raw::c_int,
        ) {
            dispatch(Action::Loading {
                browser: id(&browser),
                loading: is_loading != 0,
                back: can_go_back != 0,
                forward: can_go_forward != 0,
            });
        }

        fn on_load_end(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: ::std::os::raw::c_int,
        ) {
            if frame.is_some_and(|f| f.is_main() != 0) {
                dispatch(Action::LoadEnd { browser: id(&browser) });
            }
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            if error_code == Errorcode::ABORTED || !frame.is_some_and(|f| f.is_main() != 0) {
                return;
            }
            let code = cef::sys::cef_errorcode_t::from(error_code) as i32;
            dispatch(Action::LoadError {
                browser: id(&browser),
                code,
                text: s(error_text),
                url: s(failed_url),
            });
        }
    }
}

wrap_life_span_handler! {
    struct DimLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // Links that want a tab (target=_blank) become Dim tabs. Real
            // script popups (window.open with features — OAuth, payments)
            // keep their opener and get their own small window.
            match tab_disposition(target_disposition) {
                Some(foreground) => {
                    dispatch(Action::OpenUrl { url: s(target_url), foreground });
                    1
                }
                None => 0,
            }
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            dispatch(Action::AfterCreated(id(&browser)));
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            let bid = id(&browser);
            if ui::is_embedded_browser(bid) {
                // A tab or docked DevTools: we detach its view ourselves and
                // the window stays open.
                // Deferred: detaching destroys this browser's view.
                ui::dispatch_later(Action::DoClose(bid));
                1
            } else {
                // Popup window: let CEF close it.
                0
            }
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            ui::dispatch_later(Action::BeforeClose(id(&browser)));
        }
    }
}

/// Some(foreground) if a navigation with this disposition should open a tab.
fn tab_disposition(d: WindowOpenDisposition) -> Option<bool> {
    if d == WindowOpenDisposition::NEW_BACKGROUND_TAB {
        Some(false)
    } else if d == WindowOpenDisposition::NEW_FOREGROUND_TAB
        || d == WindowOpenDisposition::NEW_WINDOW
        || d == WindowOpenDisposition::SINGLETON_TAB
        || d == WindowOpenDisposition::SWITCH_TO_TAB
    {
        Some(true)
    } else {
        None
    }
}

wrap_request_handler! {
    struct DimRequestHandler;

    impl RequestHandler {
        // An untrusted certificate (self-signed dev servers, expired certs):
        // ask instead of failing outright. Cancel is the default.
        fn on_certificate_error(
            &self,
            browser: Option<&mut Browser>,
            cert_error: Errorcode,
            request_url: Option<&CefString>,
            _ssl_info: Option<&mut Sslinfo>,
            callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0 };
            let url = s(request_url);
            dispatch(Action::Permission(PromptRequest {
                browser: id(&browser),
                prompt_id: 0,
                origin: url.clone(),
                bits: 0,
                media: true,
                note: format!(
                    "{}: untrusted certificate ({})",
                    host_of(&url),
                    error_name(cert_error).trim_start_matches("ERR_CERT_").to_lowercase().replace('_', " ")
                ),
                callback: PromptCallback::Cert(cb.clone()),
            }));
            1
        }

        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            status: TerminationStatus,
            _error_code: ::std::os::raw::c_int,
            _error_string: Option<&CefString>,
        ) {
            let reason = if status == TerminationStatus::PROCESS_OOM {
                "out of memory"
            } else if status == TerminationStatus::PROCESS_WAS_KILLED {
                "process was killed"
            } else {
                "renderer crashed"
            };
            dispatch(Action::Crashed { browser: id(&browser), reason: reason.into() });
        }

        // ⌘-click and middle-click arrive here (not as popups) in Alloy style.
        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            match tab_disposition(target_disposition) {
                Some(foreground) => {
                    dispatch(Action::OpenUrl { url: s(target_url), foreground });
                    1
                }
                None => 0,
            }
        }
    }
}

/// "ERR_CERT_AUTHORITY_INVALID" etc.
fn error_name(code: Errorcode) -> String {
    format!("{:?}", cef::sys::cef_errorcode_t::from(code))
}

/// Host part of a URL, for messages.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_string()
}

wrap_keyboard_handler! {
    struct DimKeyboardHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: *mut u8,
            _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(e) = event else { return 0 };
            if e.type_ != KeyEventType::RAWKEYDOWN || !ui::is_embedded_browser(id(&browser)) {
                return 0;
            }
            // Esc leaves page fullscreen (Chrome's UI layer does this; Alloy has none).
            if ui::page_fullscreen() && e.windows_key_code == commands::VK_ESCAPE {
                dispatch(Action::ExitFullscreen);
                return 1;
            }
            // A permission prompt is showing: ↩ allows, esc denies.
            if ui::prompt_active() && e.modifiers & (commands::CMD | commands::CTRL | commands::ALT) == 0 {
                match e.windows_key_code {
                    commands::VK_RETURN if ui::prompt_enter_ok() => {
                        dispatch(Action::PromptAnswer { allow: true });
                        return 1;
                    }
                    commands::VK_ESCAPE => {
                        dispatch(Action::PromptAnswer { allow: false });
                        return 1;
                    }
                    _ => {}
                }
            }
            match shortcut(e.windows_key_code, e.modifiers) {
                Some(cmd) => {
                    ui::shortcut_command(cmd);
                    1
                }
                None => 0,
            }
        }
    }
}

wrap_focus_handler! {
    struct DimFocusHandler;

    impl FocusHandler {
        fn on_got_focus(&self, browser: Option<&mut Browser>) {
            dispatch(Action::PageFocused(id(&browser)));
        }
    }
}

wrap_find_handler! {
    struct DimFindHandler;

    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            _final_update: ::std::os::raw::c_int,
        ) {
            dispatch(Action::FindResult { browser: id(&browser), count, ordinal: active_match_ordinal });
        }
    }
}

const MENU_OPEN_LINK: i32 = 26500;
const MENU_COPY_LINK: i32 = 26501;
const MENU_INSPECT: i32 = 26502;
const MENU_COPY_URL: i32 = 26503;
const MENU_SEARCH: i32 = 26504;
const MENU_OPEN_IMAGE: i32 = 26505;
const MENU_COPY_IMAGE: i32 = 26506;

wrap_context_menu_handler! {
    struct DimContextMenuHandler;

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let (Some(params), Some(model)) = (params, model) else { return };
            if !us(&params.link_url()).is_empty() {
                model.insert_item_at(0, MENU_OPEN_LINK, Some(&CefString::from("Open Link in New Tab")));
                model.insert_item_at(1, MENU_COPY_LINK, Some(&CefString::from("Copy Link Address")));
                model.insert_separator_at(2);
            }
            let selection = us(&params.selection_text());
            let selection = selection.trim();
            if !selection.is_empty() {
                let label = format!(
                    "Search {} for “{}”",
                    crate::omnibox::search_name(),
                    crate::palette::truncate(selection, 30)
                );
                model.add_item(MENU_SEARCH, Some(&CefString::from(label.as_str())));
            }
            if params.has_image_contents() != 0 && !us(&params.source_url()).is_empty() {
                model.add_item(MENU_OPEN_IMAGE, Some(&CefString::from("Open Image in New Tab")));
                model.add_item(MENU_COPY_IMAGE, Some(&CefString::from("Copy Image Address")));
            }
            model.add_separator();
            model.add_item(MENU_COPY_URL, Some(&CefString::from("Copy Page URL")));
            model.add_item(MENU_INSPECT, Some(&CefString::from("Inspect Element")));
        }

        fn on_context_menu_command(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            command_id: ::std::os::raw::c_int,
            _event_flags: EventFlags,
        ) -> ::std::os::raw::c_int {
            let Some(params) = params else { return 0 };
            match command_id {
                MENU_OPEN_LINK => {
                    dispatch(Action::OpenUrl { url: us(&params.link_url()), foreground: false });
                    1
                }
                MENU_COPY_LINK => {
                    #[cfg(target_os = "macos")]
                    crate::mac::set_clipboard(&us(&params.link_url()));
                    1
                }
                MENU_SEARCH => {
                    let query = us(&params.selection_text());
                    let url = crate::omnibox::Input::Search(query.trim().to_string()).to_url();
                    dispatch(Action::OpenUrl { url, foreground: true });
                    1
                }
                MENU_OPEN_IMAGE => {
                    dispatch(Action::OpenUrl { url: us(&params.source_url()), foreground: true });
                    1
                }
                MENU_COPY_IMAGE => {
                    #[cfg(target_os = "macos")]
                    crate::mac::set_clipboard(&us(&params.source_url()));
                    1
                }
                MENU_COPY_URL => {
                    dispatch(Action::Command(Command::CopyUrl));
                    1
                }
                MENU_INSPECT => {
                    dispatch(Action::InspectAt { browser: id(&browser), x: params.xcoord(), y: params.ycoord() });
                    1
                }
                _ => 0,
            }
        }
    }
}

wrap_permission_handler! {
    struct DimPermissionHandler;

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0 };
            dispatch(Action::Permission(PromptRequest {
                browser: id(&browser),
                prompt_id: 0,
                origin: s(requesting_origin),
                bits: requested_permissions,
                media: true,
                note: String::new(),
                callback: PromptCallback::Media(cb.clone()),
            }));
            1
        }

        fn on_show_permission_prompt(
            &self,
            browser: Option<&mut Browser>,
            prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0 };
            dispatch(Action::Permission(PromptRequest {
                browser: id(&browser),
                prompt_id,
                origin: s(requesting_origin),
                bits: requested_permissions,
                media: false,
                note: String::new(),
                callback: PromptCallback::Prompt(cb.clone()),
            }));
            1
        }

        fn on_dismiss_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt_id: u64,
            _result: PermissionRequestResult,
        ) {
            dispatch(Action::PromptDismissed(prompt_id));
        }
    }
}

/// Pick a free path in ~/Downloads ("file.zip", "file (1).zip", ...).
pub fn download_dir() -> std::path::PathBuf {
    std::env::var_os("DIM_DOWNLOAD_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default().join("Downloads")
    })
}

fn download_path(name: &str) -> std::path::PathBuf {
    let dir = download_dir();
    let name = if name.is_empty() { "download" } else { name };
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .expect("free download name")
}

wrap_download_handler! {
    struct DimDownloadHandler;

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            let path = download_path(&s(suggested_name));
            if let Some(cb) = callback {
                cb.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            _callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let path = us(&item.full_path());
            let name = path.rsplit('/').next().unwrap_or("").to_string();
            if name.is_empty() {
                return;
            }
            let state = if item.is_complete() != 0 {
                ui::DownloadState::Done
            } else if item.is_canceled() != 0 || item.is_interrupted() != 0 {
                ui::DownloadState::Failed
            } else {
                ui::DownloadState::Progress(item.percent_complete().max(0))
            };
            dispatch(Action::Download { name, path, state });
        }
    }
}

wrap_download_image_callback! {
    pub struct FaviconCallback {
        tab: u32,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            image_url: Option<&CefString>,
            _http_status_code: ::std::os::raw::c_int,
            image: Option<&mut Image>,
        ) {
            if let Some(img) = image {
                dispatch(Action::FaviconLoaded { tab: self.tab, url: s(image_url), image: img.clone() });
            }
        }
    }
}
