#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
// Like ade-core's test-loopback: the e2e harness never reaches a release build.
#[cfg(all(feature = "e2e", not(debug_assertions)))]
compile_error!("the e2e feature cannot be enabled in a release build");

#[cfg(feature = "e2e")]
mod e2e;
mod frames;
mod qwen_console;
mod repositories;
mod upgrade;
#[cfg(not(feature = "e2e"))]
mod window_close;
mod window_frame;

use ade_platform::PlatformConfig;
use tauri::{Manager, WindowEvent};

use bridge::Bridge;

#[tauri::command]
fn ui_ready(app: tauri::AppHandle, webview: tauri::Webview) {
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
        bridge::core_open,
        bridge::core_send,
        bridge::core_close,
        upgrade::core_restart,
        window_close::window_watch_close,
        window_close::window_close_response,
        window_close::window_finish_close,
        upgrade::desktop_build,
        qwen_console::open_qwen_console,
        qwen_console::refresh_qwen_consoles,
        repositories::list_repositories,
        window_frame::window_action,
        window_frame::window_maximized,
    ]
}

#[cfg(feature = "e2e")]
fn handlers() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        ui_ready,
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
        e2e::e2e_log,
        e2e::e2e_finish,
        e2e::e2e_hidden_webview,
        e2e::e2e_shot,
        e2e::e2e_window_actions,
        e2e::e2e_note,
        e2e::e2e_wait,
    ]
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(not(feature = "e2e"))]
    let builder = builder.manage(window_close::CloseRequests::default());
    #[cfg(feature = "e2e")]
    let builder = builder
        .register_uri_scheme_protocol(e2e::WEBVIEW_FIXTURE_SCHEME, |_, _| e2e::webview_fixture());
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(Bridge::new(platform_config()))
        .manage(qwen_console::Consoles::default())
        .invoke_handler(handlers())
        .setup(|app| {
            window_frame::open(app.handle())?;
            qwen_console::start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Destroyed => {
                window.state::<Bridge>().close_label(window.label());
                qwen_console::window_destroyed(window);
            }
            #[cfg(not(feature = "e2e"))]
            WindowEvent::CloseRequested { api, .. }
                if window.label() == "main"
                    && window.state::<window_close::CloseRequests>().ask_webview(
                        window
                            .state::<Bridge>()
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
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("start adehq");
}
