//! The desktop window's own frame (ADE-19). On Linux the window has no system title bar: ADE's top
//! bar is the header, and its buttons and drags reach the window through Tauri's window API here.
//! Resizing needs no code: for an undecorated resizable window on Linux, tauri-runtime-wry 2.13
//! starts the compositor's resize from a 5 px inset at every edge and corner
//! (`undecorated_resizing.rs`, `attach_resize_handler`).
//!
//! The window also tells the interface the system locale before the page loads
//! (`ade_platform::interface_locale`), and the system's colour scheme then and on each change
//! (ADE-204).

use ade_platform::{
    EDITOR_SUPPORTED, OWN_WINDOW_FRAME, SystemScheme, interface_locale, system_scheme,
};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::time::Duration;
use tauri::{AppHandle, Manager, Theme, WebviewWindowBuilder, webview::PageLoadEvent};

/// How long a busy WebView2 gets before the one more try. Its team advises to wait and try again,
/// without a time (WebView2Feedback #2065); the person sees no window meanwhile, so it is short.
const BUSY_WAIT: Duration = Duration::from_secs(3);
/// `HRESULT_FROM_WIN32(ERROR_BUSY)` as `windows::core::Error` prints it: the browser process of
/// WebView2's data folder is still closing. Only Windows has it. Tauri passes the error on whole,
/// in `Runtime(CreateWebview(..))`, but a crate that depends on `tauri` alone cannot name its type.
const BUSY: &str = "0x800700AA";

/// What the interface reads as `window.__ADE_DESKTOP__` (ui/src/desktop.ts).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopWindow {
    locale: Option<String>,
    own_frame: bool,
    editor_supported: bool,
    /// Absent where only the window's theme tells it, which exists once the window does; the
    /// page's media query is right there until then.
    color_scheme: Option<SystemScheme>,
}

/// `open`, with one more try when ADE is opened again while its last window is still closing.
pub fn open_waiting(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    once_more_if_busy(|| open(app), std::thread::sleep)
}

/// A failed try leaves nothing behind: Tauri registers the window and its label on success alone.
fn once_more_if_busy(
    mut open: impl FnMut() -> Result<(), Box<dyn Error>>,
    wait: impl FnOnce(Duration),
) -> Result<(), Box<dyn Error>> {
    match open() {
        Err(error) if error.to_string().contains(BUSY) => {
            wait(BUSY_WAIT);
            open()
        }
        result => result,
    }
}

/// Opens the window `tauri.conf.json` describes there with `create: false`: without the system
/// frame where ADE draws its own, and with the desktop facts the interface reads first.
fn open(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    let config = app
        .config()
        .app
        .windows
        .first()
        .ok_or("tauri.conf.json describes no window")?;
    let facts = DesktopWindow {
        locale: interface_locale(),
        own_frame: OWN_WINDOW_FRAME,
        editor_supported: EDITOR_SUPPORTED,
        color_scheme: tauri::async_runtime::block_on(system_scheme()),
    };
    let script = format!(
        "Object.defineProperty(window, \"__ADE_DESKTOP__\", {{ value: Object.freeze({}) }});",
        serde_json::to_string(&facts)?
    );
    // The terminal pastes and copies from script here (ADE-459): WebKitGTK has no Ctrl+Shift+V
    // outside a Latin layout. This window shows only the bundled interface; the consoles with
    // vendor pages build their own windows and do not get this.
    let mut builder = WebviewWindowBuilder::from_config(app, config)?
        .initialization_script(script)
        .enable_clipboard_access()
        .on_page_load(|window, payload| {
            if matches!(payload.event(), PageLoadEvent::Finished) {
                tell_scheme(window.app_handle());
            }
        });
    if OWN_WINDOW_FRAME {
        builder = builder.decorations(false);
    }
    builder.build()?;
    Ok(())
}

/// Tells the interface the system's colour scheme: what the platform reads, else the window's
/// theme, which follows the system's setting. `ui/src/shell/themes.ts` listens.
pub fn tell_scheme(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let scheme = match system_scheme().await {
            Some(scheme) => scheme,
            None => match window.theme() {
                Ok(Theme::Dark) => SystemScheme::Dark,
                Ok(Theme::Light) => SystemScheme::Light,
                _ => return,
            },
        };
        let Ok(detail) = serde_json::to_string(&scheme) else {
            return;
        };
        // A window that closed meanwhile has no page to tell.
        let _ = window.eval(format!(
            "window.dispatchEvent(new CustomEvent(\"ade-color-scheme\", {{ detail: {detail} }}));"
        ));
    });
}

/// What the header asks of its window.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowAction {
    Minimize,
    ToggleMaximize,
    Close,
    /// A press on the header's empty space moved past the drag threshold: the compositor moves
    /// the window from here, so KDE's quick tiling and maximize at the top edge apply.
    Drag,
}

impl WindowAction {
    #[cfg(feature = "e2e")]
    fn name(self) -> &'static str {
        match self {
            Self::Minimize => "minimize",
            Self::ToggleMaximize => "toggle-maximize",
            Self::Close => "close",
            Self::Drag => "drag",
        }
    }
}

#[tauri::command]
pub fn window_action(window: tauri::Window, action: WindowAction) -> Result<(), String> {
    // The e2e build records an action once its window call returned Ok, so an arm that skips
    // the call records nothing.
    let called = |result: tauri::Result<()>| {
        #[cfg(feature = "e2e")]
        if result.is_ok() {
            crate::e2e::window_action(action.name());
        }
        result
    };
    match action {
        WindowAction::Minimize => called(window.minimize()),
        WindowAction::ToggleMaximize => match window.is_maximized() {
            Ok(true) => called(window.unmaximize()),
            Ok(false) => called(window.maximize()),
            Err(error) => Err(error),
        },
        // Emits CloseRequested first, as the system frame's close button does.
        WindowAction::Close => called(window.close()),
        WindowAction::Drag => called(window.start_dragging()),
    }
    .map_err(|error| error.to_string())
}

/// Whether the window is maximized: the middle button shows restore then.
#[tauri::command]
pub fn window_maximized(window: tauri::Window) -> Result<bool, String> {
    window.is_maximized().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUSY_ERROR: &str = "runtime error: failed to create webview: WebView2 error: \
        WindowsError(Error { code: HRESULT(0x800700AA), message: \"in use\" })";
    const OTHER_ERROR: &str = "runtime error: failed to create webview: WebView2 error: \
        WindowsError(Error { code: HRESULT(0x80070005), message: \"denied\" })";

    /// Opens a window whose tries end with `results`; returns the end, the tries and the waits.
    fn run(results: &[Result<(), &str>]) -> (Result<(), String>, usize, Vec<Duration>) {
        let mut tries = 0;
        let mut waits = Vec::new();
        let end = once_more_if_busy(
            || {
                tries += 1;
                results[tries - 1].map_err(Into::into)
            },
            |time| waits.push(time),
        );
        (end.map_err(|error| error.to_string()), tries, waits)
    }

    #[test]
    fn a_busy_web_view_gets_one_more_try_after_a_wait() {
        assert_eq!(
            run(&[Err(BUSY_ERROR), Ok(())]),
            (Ok(()), 2, vec![BUSY_WAIT])
        );
    }

    #[test]
    fn a_web_view_that_stays_busy_is_not_tried_a_third_time() {
        assert_eq!(
            run(&[Err(BUSY_ERROR), Err(BUSY_ERROR), Ok(())]),
            (Err(BUSY_ERROR.to_owned()), 2, vec![BUSY_WAIT])
        );
    }

    #[test]
    fn any_other_end_of_the_first_try_stands() {
        assert_eq!(run(&[Ok(())]), (Ok(()), 1, vec![]));
        assert_eq!(
            run(&[Err(OTHER_ERROR), Ok(())]),
            (Err(OTHER_ERROR.to_owned()), 1, vec![])
        );
    }
}
