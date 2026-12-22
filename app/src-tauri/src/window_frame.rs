//! The desktop window's own frame (ADE-19). On Linux the window has no system title bar: ADE's top
//! bar is the header, and its buttons and drags reach the window through Tauri's window API here.
//! Resizing needs no code: for an undecorated resizable window on Linux, tauri-runtime-wry 2.13
//! starts the compositor's resize from a 5 px inset at every edge and corner
//! (`undecorated_resizing.rs`, `attach_resize_handler`).
//!
//! The window also tells the interface the system locale before the page loads
//! (`ade_platform::interface_locale`).

use ade_platform::{EDITOR_SUPPORTED, OWN_WINDOW_FRAME, interface_locale};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, WebviewWindowBuilder};

/// What the interface reads as `window.__ADE_DESKTOP__` (ui/src/desktop.ts).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopWindow {
    locale: Option<String>,
    own_frame: bool,
    editor_supported: bool,
}

/// Opens the window `tauri.conf.json` describes there with `create: false`: without the system
/// frame where ADE draws its own, and with the desktop facts the interface reads first.
pub fn open(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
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
        .enable_clipboard_access();
    if OWN_WINDOW_FRAME {
        builder = builder.decorations(false);
    }
    builder.build()?;
    Ok(())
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
