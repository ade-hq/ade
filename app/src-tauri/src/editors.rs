//! This bridge belongs to the local ADE window. The core and phone transports
//! have no editor launch operation.
use std::path::Path;

fn main_window(webview: &tauri::Webview) -> Result<(), &'static str> {
    if webview.label() != "main" {
        return Err("The editor is available from the ADE window");
    }
    Ok(())
}

#[tauri::command]
pub async fn editor_options(
    webview: tauri::Webview,
) -> Result<Vec<ade_platform::EditorOption>, &'static str> {
    main_window(&webview)?;
    Ok(ade_platform::editor_options())
}

#[tauri::command]
pub async fn open_editor(
    webview: tauri::Webview,
    id: String,
    command: Option<String>,
    folder: String,
) -> Result<(), &'static str> {
    main_window(&webview)?;
    ade_platform::open_editor(&id, command.as_deref(), Path::new(&folder))
        .map_err(|_| "Could not start the editor for this folder")
}

/// The file is one the core found in the project's folders (core-ipc.md 4.5.14).
#[tauri::command]
pub async fn open_file(
    webview: tauri::Webview,
    id: String,
    command: Option<String>,
    file: String,
    place: Option<ade_platform::FilePlace>,
) -> Result<(), &'static str> {
    main_window(&webview)?;
    ade_platform::open_file(&id, command.as_deref(), Path::new(&file), place)
        .map_err(|_| "Could not start the editor for this file")
}

#[tauri::command]
pub async fn editor_takes_line(
    webview: tauri::Webview,
    id: String,
    command: Option<String>,
) -> Result<bool, &'static str> {
    main_window(&webview)?;
    Ok(ade_platform::editor_takes_line(&id, command.as_deref()))
}
