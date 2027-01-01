#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_menu;
mod bridge;
#[cfg(not(feature = "e2e"))]
mod daily_backup;
mod editors;
mod failed_start;
// Like ade-core's test-loopback: the e2e harness never reaches a release build.
#[cfg(all(feature = "e2e", not(debug_assertions)))]
compile_error!("the e2e feature cannot be enabled in a release build");

#[cfg(feature = "e2e")]
mod e2e;
mod frames;
mod opens;
mod qwen_console;
mod repositories;
mod start_cause;
mod upgrade;
#[cfg(not(feature = "e2e"))]
mod window_close;
mod window_frame;

use ade_platform::PlatformConfig;
use tauri::{Manager, Url, WindowEvent};
use tauri_plugin_opener::OpenerExt;

use bridge::Bridge;

#[tauri::command]
fn ui_ready(app: tauri::AppHandle, webview: tauri::Webview) {
    failed_start::opened();
    if std::env::var("ADE_SMOKE_TEST").as_deref() == Ok("1") {
        println!("ADE_UI_READY");
        app.exit(0);
        return;
    }
    #[cfg(feature = "e2e")]
    e2e::start(&webview);
    #[cfg(not(feature = "e2e"))]
    let _ = webview;
}

#[tauri::command]
fn open_output_url(webview: tauri::Webview, target: &str) -> Result<(), &'static str> {
    if webview.label() != "main" {
        return Err("Output links open from the ADE window");
    }
    let invalid = "Invalid output URL";
    let (scheme, path) = target.split_once("://").ok_or(invalid)?;
    let authority = path.split(['/', '?', '#']).next().unwrap_or_default();
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || authority.is_empty()
        || authority.contains('@')
        || target.contains('\\')
        || target.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(invalid);
    }
    let url = Url::parse(target).map_err(|_| invalid)?;
    if url.host().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid);
    }
    webview
        .app_handle()
        .opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| "Could not open output URL")
}

#[cfg(not(feature = "e2e"))]
fn platform_config() -> PlatformConfig {
    PlatformConfig::default()
}

#[cfg(feature = "e2e")]
fn platform_config() -> PlatformConfig {
    e2e::platform_config()
}

#[cfg(not(feature = "e2e"))]
fn handlers() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        ui_ready,
        failed_start::core_not_reached,
        failed_start::core_request_problem,
        failed_start::project_opening_slow,
        failed_start::terminal_view_repair,
        open_output_url,
        editors::editor_options,
        editors::open_editor,
        editors::open_file,
        editors::editor_takes_line,
        bridge::core_open,
        bridge::core_send,
        bridge::core_close,
        upgrade::core_restart,
        daily_backup::daily_backup_status,
        daily_backup::daily_backup_list,
        daily_backup::daily_backup_restore,
        window_close::window_watch_close,
        window_close::window_close_response,
        window_close::window_finish_close,
        upgrade::desktop_build,
        qwen_console::open_qwen_console,
        qwen_console::refresh_qwen_consoles,
        repositories::list_repositories,
        window_frame::window_action,
        window_frame::window_maximized,
        window_frame::window_limits_visible,
        window_frame::window_full_screen,
        window_frame::window_theme,
        opens::window_watch_opens,
        opens::window_badge,
        app_menu::window_watch_menu,
        app_menu::window_menu_words,
        app_menu::window_menu_new_terminal,
    ]
}

#[cfg(feature = "e2e")]
fn handlers() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        ui_ready,
        failed_start::core_not_reached,
        failed_start::core_request_problem,
        failed_start::project_opening_slow,
        failed_start::terminal_view_repair,
        open_output_url,
        editors::editor_options,
        editors::open_editor,
        editors::open_file,
        editors::editor_takes_line,
        bridge::core_open,
        bridge::core_send,
        bridge::core_close,
        // No core_restart: an e2e window never stops the script's test core.
        upgrade::desktop_build,
        qwen_console::open_qwen_console,
        qwen_console::refresh_qwen_consoles,
        repositories::list_repositories,
        window_frame::window_action,
        window_frame::window_maximized,
        window_frame::window_limits_visible,
        window_frame::window_full_screen,
        window_frame::window_theme,
        opens::window_watch_opens,
        opens::window_badge,
        app_menu::window_watch_menu,
        app_menu::window_menu_words,
        app_menu::window_menu_new_terminal,
        e2e::e2e_log,
        e2e::e2e_finish,
        e2e::e2e_hidden_webview,
        e2e::e2e_shot,
        e2e::e2e_window_actions,
        e2e::e2e_note,
        e2e::e2e_wait,
        e2e::e2e_notices_start,
        e2e::e2e_notices,
        e2e::e2e_press_notice,
    ]
}

fn main() {
    let first = std::env::args_os().nth(1);
    // Names the build and opens no window, like `ade-core --version`.
    if first
        .as_ref()
        .is_some_and(|argument| argument == "--version")
    {
        println!("ade-desktop {}", ade_platform::build_id());
        return;
    }
    ade_platform::name_windows();
    if first.is_some_and(|argument| argument == failed_start::MESSAGE_FLAG) {
        failed_start::show_message(std::env::args_os().nth(2));
        return;
    }
    failed_start::watch(platform_config());
    let started_on = ade_platform::Opening::from_process();
    let builder = tauri::Builder::default();
    #[cfg(not(feature = "e2e"))]
    let builder = builder.manage(window_close::CloseRequests::default());
    #[cfg(feature = "e2e")]
    let builder = builder
        .register_uri_scheme_protocol(e2e::WEBVIEW_FIXTURE_SCHEME, |_, _| e2e::webview_fixture());
    let app = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(Bridge::new(platform_config()))
        .manage(qwen_console::Consoles::default())
        .manage(opens::Opens::default())
        .manage(window_frame::SchemeReads::default())
        .manage(window_frame::FullScreen::default())
        .manage(app_menu::MenuActions::default())
        .invoke_handler(handlers())
        .setup(move |app| {
            if opens::serve(app.handle(), started_on) {
                std::process::exit(0);
            }
            // Without WebView2, Tauri on Windows opens a message box of its own and waits for a
            // press before it returns the error, on a machine nobody sits at too.
            if ade_platform::WEBVIEW_MUST_BE_FOUND
                && let Err(error) = tauri::webview_version()
            {
                failed_start::end(&std::io::Error::other(format!(
                    "no web view runtime was found: {error}"
                )));
            }
            // Returned from here, an error would become a panic that names only its last cause.
            if let Err(error) = window_frame::open_waiting(app.handle()) {
                failed_start::end(error.as_ref());
            }
            #[cfg(not(feature = "e2e"))]
            window_close::watch_quit(app.handle());
            window_frame::watch_full_screen(app.handle());
            // Without it the menu Tauri gives macOS stays, and its Quit, Hide and Edit still work.
            let _ = app_menu::install(app.handle());
            qwen_console::start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Destroyed => {
                window.state::<Bridge>().close_label(window.label());
                if window.label() == "main" {
                    window.state::<app_menu::MenuActions>().window_destroyed();
                }
                qwen_console::window_destroyed(window);
            }
            WindowEvent::ThemeChanged(_) if window.label() == "main" => {
                window_frame::tell_scheme(window.app_handle());
            }
            #[cfg(not(feature = "e2e"))]
            WindowEvent::CloseRequested { api, .. }
                if window.label() == "main"
                    && window.state::<window_close::CloseRequests>().ask_webview(
                        window
                            .state::<Bridge>()
                            .core_starts
                            .closing_core
                            .load(std::sync::atomic::Ordering::Acquire),
                    ) =>
            {
                api.prevent_close();
            }
            #[cfg(feature = "e2e")]
            WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                e2e::close_requested(api);
            }
            // ADE-1206 probe, branch real/ade-1206-native-drop only: what the native layer hands
            // over for a file dragged onto the window. File names, sizes and the bytes of a file
            // of at most 256 bytes; never a whole path.
            #[cfg(feature = "e2e")]
            WindowEvent::DragDrop(event) => {
                let files = |paths: &[std::path::PathBuf]| {
                    paths
                        .iter()
                        .map(|path| {
                            let name = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            match std::fs::read(path) {
                                Ok(bytes) if bytes.len() <= 256 => {
                                    let hex: String =
                                        bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                                    format!(" name={name} size={} hex={hex}", bytes.len())
                                }
                                Ok(bytes) => format!(" name={name} size={} hex=long", bytes.len()),
                                Err(_) => format!(" name={name} size=unread hex=unread"),
                            }
                        })
                        .collect::<String>()
                };
                let label = window.label();
                match event {
                    tauri::DragDropEvent::Enter { paths, position } => println!(
                        "ADE_E2E native-drop kind=enter label={label} x={} y={} paths={}{}",
                        position.x,
                        position.y,
                        paths.len(),
                        files(paths)
                    ),
                    tauri::DragDropEvent::Over { position } => println!(
                        "ADE_E2E native-drop kind=over label={label} x={} y={}",
                        position.x, position.y
                    ),
                    tauri::DragDropEvent::Drop { paths, position } => println!(
                        "ADE_E2E native-drop kind=drop label={label} x={} y={} paths={}{}",
                        position.x,
                        position.y,
                        paths.len(),
                        files(paths)
                    ),
                    tauri::DragDropEvent::Leave => {
                        println!("ADE_E2E native-drop kind=leave label={label}");
                    }
                    _ => println!("ADE_E2E native-drop kind=other label={label}"),
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|error| failed_start::end(&error));
    app.run(|app, event| {
        #[cfg(not(feature = "e2e"))]
        {
            if matches!(event, tauri::RunEvent::Exit) {
                daily_backup::shutdown();
            }
            window_close::run_event(app, &event);
        }
        #[cfg(feature = "e2e")]
        let _ = (app, event);
    });
}
