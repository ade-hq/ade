//! Mac-4: the application menu in the macOS menu bar, with the usual items of a Mac app and
//! «Settings…» on ⌘, (platform.md 8). Its own items start the interface's actions: the page gets
//! the id `ui/src/actions/keys.ts` gives the action and runs what its keys run. Tauri gives a menu
//! to macOS alone, so the windows on Linux and Windows keep no menu bar.

use std::error::Error;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tauri::menu::{
    AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu, WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Manager, State, ipc::Channel};

/// The items that start an action of the interface: the action's id in `keys.ts`, the item's
/// text and its keys, the same as the page's.
const SETTINGS: (&str, &str, &str) = ("settings", "Settings…", "CmdOrCtrl+,");
const NEW_TERMINAL: (&str, &str, &str) = ("newTerminal", "New Terminal", "CmdOrCtrl+T");
const PALETTE: (&str, &str, &str) = ("palette", "Command Palette…", "CmdOrCtrl+K");

#[derive(Default)]
pub struct MenuActions(Mutex<Page>);

#[derive(Default)]
struct Page {
    channel: Option<Channel<String>>,
    /// Chosen before the page listened, while the window was opening. Only the last one counts.
    waiting: Option<&'static str>,
}

impl MenuActions {
    fn page(&self) -> MutexGuard<'_, Page> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn give(&self, action: &'static str) {
        let mut page = self.page();
        let sent = page
            .channel
            .as_ref()
            .is_some_and(|channel| channel.send(action.to_owned()).is_ok());
        if !sent {
            page.waiting = Some(action);
        }
    }

    /// The window's page is gone: what comes next waits for the page of the next window.
    pub fn window_destroyed(&self) {
        self.page().channel = None;
    }
}

#[tauri::command]
pub fn window_watch_menu(state: State<'_, MenuActions>, channel: Channel<String>) {
    // Sent under the lock, so that an item chosen now stays the last one.
    let mut page = state.page();
    if let Some(action) = page.waiting.take()
        && channel.send(action.to_owned()).is_err()
    {
        page.waiting = Some(action);
    }
    page.channel = Some(channel);
}

/// Puts this menu in place of the one Tauri gives macOS. Elsewhere there is none to replace.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    if app.menu().is_none() {
        return Ok(());
    }
    app.set_menu(build(app)?)?;
    app.on_menu_event(chosen);
    Ok(())
}

fn build(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let package = app.package_info();
    let config = app.config();
    let about = AboutMetadata {
        name: Some(package.name.clone()),
        version: Some(package.version.to_string()),
        copyright: config.bundle.copyright.clone(),
        authors: config
            .bundle
            .publisher
            .clone()
            .map(|publisher| vec![publisher]),
        ..Default::default()
    };
    let item =
        |(id, text, keys): (&str, &str, &str)| MenuItem::with_id(app, id, text, true, Some(keys));
    let separator = || PredefinedMenuItem::separator(app);
    let application = Submenu::with_items(
        app,
        package.name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(app, None, Some(about))?,
            &separator()?,
            &item(SETTINGS)?,
            &separator()?,
            &PredefinedMenuItem::services(app, None)?,
            &separator()?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &separator()?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &item(NEW_TERMINAL)?,
            &separator()?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &separator()?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &item(PALETTE)?,
            &separator()?,
            &PredefinedMenuItem::fullscreen(app, None)?,
        ],
    )?;
    // macOS lists the open windows in the submenu with this id.
    let window = Submenu::with_id_and_items(
        app,
        WINDOW_SUBMENU_ID,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, None)?,
            &separator()?,
            &PredefinedMenuItem::bring_all_to_front(app, None)?,
        ],
    )?;
    Menu::with_items(app, &[&application, &file, &edit, &view, &window])
}

/// An item of the interface brings its window forward, or opens it when it was closed to the
/// Dock, and the page runs the action once it listens.
fn chosen(app: &AppHandle, event: MenuEvent) {
    let Some(action) = [SETTINGS, NEW_TERMINAL, PALETTE]
        .into_iter()
        .map(|(id, _, _)| id)
        .find(|id| event.id() == *id)
    else {
        return;
    };
    match app.get_webview_window("main") {
        Some(window) => {
            // The page still runs the action when the system keeps the window back.
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        // A window that does not open takes no action; the next choice tries again.
        None if open_closed(app).is_err() => return,
        None => {}
    }
    app.state::<MenuActions>().give(action);
}

/// Opens the window that closed to the Dock as a click in the Dock does, so that its close choice
/// starts afresh and a core the close stopped starts again (platform.md 8).
#[cfg(not(feature = "e2e"))]
fn open_closed(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    crate::window_close::open_closed(app)
}

/// The e2e window never closes to the Dock.
#[cfg(feature = "e2e")]
fn open_closed(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    crate::window_frame::open_waiting(app)
}
