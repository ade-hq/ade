//! Mac-4: the application menu in the macOS menu bar, with the usual items of a Mac app and
//! «Settings…» on ⌘, (platform.md 8). Its own items start the interface's actions: the page gets
//! the id `ui/src/actions/keys.ts` gives the action and runs what its keys run. Tauri gives a menu
//! to macOS alone, so the windows on Linux and Windows keep no menu bar.
//!
//! ADE-618: the page tells the menu its words in the window's language, and whether «New Terminal»
//! can run now (`ui/src/core/desktop-menu.ts`).

use std::error::Error;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ade_platform::Paths;
use serde::{Deserialize, Serialize};
use tauri::menu::{
    AboutMetadata, IsMenuItem, Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem,
    Submenu, WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Manager, State, Wry, ipc::Channel};

use crate::bridge::Bridge;

/// The items that start an action of the interface: the action's id in `keys.ts` and the item's
/// keys, the same as the page's.
const SETTINGS: (&str, &str) = ("settings", "CmdOrCtrl+,");
const NEW_TERMINAL: (&str, &str) = ("newTerminal", "CmdOrCtrl+T");
const PALETTE: (&str, &str) = ("palette", "CmdOrCtrl+K");

/// The words before any page has told its own: the very first start.
const ENGLISH: &str = include_str!("../../../ui/src/i18n/menu-bar/en.json");
/// The words last told, in the state directory (platform.md 4.2).
const TOLD: &str = "menu-words.json";

/// The menu's texts in one language, as `ui/src/i18n/menu-bar` names them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Words {
    about: String,
    settings: String,
    services: String,
    hide: String,
    hide_others: String,
    show_all: String,
    quit: String,
    file: String,
    new_terminal: String,
    close_window: String,
    edit: String,
    undo: String,
    redo: String,
    cut: String,
    copy: String,
    paste: String,
    select_all: String,
    view: String,
    palette: String,
    full_screen: String,
    window: String,
    minimize: String,
    zoom: String,
    bring_all_to_front: String,
}

type Word = fn(&Words) -> &str;

/// The items with a text, each with its place in the words.
#[derive(Default)]
struct Named(Vec<(MenuItemKind<Wry>, Word)>);

impl Named {
    fn add<Item: IsMenuItem<Wry>>(&mut self, word: Word, item: Item) -> Item {
        self.0.push((item.kind(), word));
        item
    }

    /// Changes the texts of the items in place. A new menu instead would close the one the person
    /// holds open: muda ends the tracking of a menu it drops.
    fn show(&self, words: &Words) -> tauri::Result<()> {
        for (item, word) in &self.0 {
            let text = word(words);
            match item {
                MenuItemKind::MenuItem(item) => item.set_text(text)?,
                MenuItemKind::Submenu(item) => item.set_text(text)?,
                MenuItemKind::Predefined(item) => item.set_text(text)?,
                MenuItemKind::Check(item) => item.set_text(text)?,
                MenuItemKind::Icon(item) => item.set_text(text)?,
            }
        }
        Ok(())
    }
}

/// The menu in the menu bar.
struct Bar {
    words: Words,
    named: Named,
    new_terminal: MenuItem<Wry>,
}

#[derive(Default)]
pub struct MenuActions {
    page: Mutex<Page>,
    /// None where the system has no menu bar.
    bar: Mutex<Option<Bar>>,
}

#[derive(Default)]
struct Page {
    channel: Option<Channel<String>>,
    /// Chosen before the page listened, while the window was opening. Only the last one counts.
    waiting: Option<&'static str>,
}

impl MenuActions {
    fn page(&self) -> MutexGuard<'_, Page> {
        self.page.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bar(&self) -> MutexGuard<'_, Option<Bar>> {
        self.bar.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// The window's page is gone: what comes next waits for the page of the next window, which
    /// opens without a project, so no terminal can be opened until it says so. The words stay.
    pub fn window_destroyed(&self) {
        self.page().channel = None;
        if let Some(bar) = self.bar().as_ref() {
            let _ = bar.new_terminal.set_enabled(false);
        }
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

/// The menu's words in the window's language. The page tells them when it opens and on each
/// change of the language.
#[tauri::command]
pub fn window_menu_words(app: AppHandle, words: Words) {
    on_bar(&app, move |app, bar| {
        if bar.words == words {
            return;
        }
        if let Err(error) = bar.named.show(&words) {
            eprintln!("Could not name the items of the application menu: {error}");
        }
        if let Ok(platform) = app.state::<Bridge>().platform()
            && let Err(error) = keep(platform.paths.as_ref(), &words)
        {
            eprintln!("Could not keep the words of the application menu: {error}");
        }
        bar.words = words;
    });
}

/// Whether ⌘T would open a terminal on the page now. The page tells it when it opens and on each
/// change.
#[tauri::command]
pub fn window_menu_new_terminal(app: AppHandle, ready: bool) {
    on_bar(&app, move |_, bar| {
        let _ = bar.new_terminal.set_enabled(ready);
    });
}

/// Changes the menu, where there is one, on the main thread, which its items belong to.
fn on_bar(app: &AppHandle, change: impl FnOnce(&AppHandle, &mut Bar) + Send + 'static) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let actions = handle.state::<MenuActions>();
        let mut bar = actions.bar();
        if let Some(bar) = bar.as_mut() {
            change(&handle, bar);
        }
    });
}

/// The words the last page told, in an earlier run too. A file that cannot be read, or that
/// another version wrote with other items, gives way to English until the page speaks.
fn last_told(paths: Option<&dyn Paths>) -> serde_json::Result<Words> {
    paths
        .and_then(|paths| std::fs::read(paths.dirs().state.join(TOLD)).ok())
        .and_then(|told| serde_json::from_slice(&told).ok())
        .map_or_else(|| serde_json::from_str(ENGLISH), Ok)
}

fn keep(paths: &dyn Paths, words: &Words) -> Result<(), Box<dyn Error>> {
    let state = &paths.dirs().state;
    paths.ensure_private_dir(state)?;
    std::fs::write(state.join(TOLD), serde_json::to_vec(words)?)?;
    Ok(())
}

/// Puts this menu in place of the one Tauri gives macOS. Elsewhere there is none to replace.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    if app.menu().is_none() {
        return Ok(());
    }
    let platform = app.state::<Bridge>().platform().ok();
    let words = last_told(platform.as_ref().map(|platform| platform.paths.as_ref()))?;
    let mut named = Named::default();
    let new_terminal = named.add(
        |words| &words.new_terminal,
        // Until the page says that a terminal can be opened.
        MenuItem::with_id(app, NEW_TERMINAL.0, "", false, Some(NEW_TERMINAL.1))?,
    );
    let menu = build(app, &mut named, &new_terminal)?;
    named.show(&words)?;
    app.set_menu(menu)?;
    app.on_menu_event(chosen);
    *app.state::<MenuActions>().bar() = Some(Bar {
        words,
        named,
        new_terminal,
    });
    Ok(())
}

/// The menu without its texts, which `Named::show` gives.
fn build(
    app: &AppHandle,
    named: &mut Named,
    new_terminal: &MenuItem<Wry>,
) -> tauri::Result<Menu<Wry>> {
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
    let item = |(id, keys): (&str, &str)| MenuItem::with_id(app, id, "", true, Some(keys));
    let separator = || PredefinedMenuItem::separator(app);
    // macOS shows the app's own name in its place.
    let application = Submenu::with_items(
        app,
        package.name.clone(),
        true,
        &[
            &named.add(
                |words| &words.about,
                PredefinedMenuItem::about(app, None, Some(about))?,
            ),
            &separator()?,
            &named.add(|words| &words.settings, item(SETTINGS)?),
            &separator()?,
            &named.add(
                |words| &words.services,
                PredefinedMenuItem::services(app, None)?,
            ),
            &separator()?,
            &named.add(|words| &words.hide, PredefinedMenuItem::hide(app, None)?),
            &named.add(
                |words| &words.hide_others,
                PredefinedMenuItem::hide_others(app, None)?,
            ),
            &named.add(
                |words| &words.show_all,
                PredefinedMenuItem::show_all(app, None)?,
            ),
            &separator()?,
            &named.add(|words| &words.quit, PredefinedMenuItem::quit(app, None)?),
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "",
        true,
        &[
            new_terminal,
            &separator()?,
            &named.add(
                |words| &words.close_window,
                PredefinedMenuItem::close_window(app, None)?,
            ),
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "",
        true,
        &[
            &named.add(|words| &words.undo, PredefinedMenuItem::undo(app, None)?),
            &named.add(|words| &words.redo, PredefinedMenuItem::redo(app, None)?),
            &separator()?,
            &named.add(|words| &words.cut, PredefinedMenuItem::cut(app, None)?),
            &named.add(|words| &words.copy, PredefinedMenuItem::copy(app, None)?),
            &named.add(|words| &words.paste, PredefinedMenuItem::paste(app, None)?),
            &named.add(
                |words| &words.select_all,
                PredefinedMenuItem::select_all(app, None)?,
            ),
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "",
        true,
        &[
            &named.add(|words| &words.palette, item(PALETTE)?),
            &separator()?,
            &named.add(
                |words| &words.full_screen,
                PredefinedMenuItem::fullscreen(app, None)?,
            ),
        ],
    )?;
    // macOS lists the open windows in the submenu with this id.
    let window = Submenu::with_id_and_items(
        app,
        WINDOW_SUBMENU_ID,
        "",
        true,
        &[
            &named.add(
                |words| &words.minimize,
                PredefinedMenuItem::minimize(app, None)?,
            ),
            &named.add(
                |words| &words.zoom,
                PredefinedMenuItem::maximize(app, None)?,
            ),
            &separator()?,
            &named.add(
                |words| &words.bring_all_to_front,
                PredefinedMenuItem::bring_all_to_front(app, None)?,
            ),
        ],
    )?;
    Menu::with_items(
        app,
        &[
            &application,
            &named.add(|words| &words.file, file),
            &named.add(|words| &words.edit, edit),
            &named.add(|words| &words.view, view),
            &named.add(|words| &words.window, window),
        ],
    )
}

/// An item of the interface brings its window forward, or opens it when it was closed to the
/// Dock, and the page runs the action once it listens.
fn chosen(app: &AppHandle, event: MenuEvent) {
    let Some(action) = [SETTINGS, NEW_TERMINAL, PALETTE]
        .into_iter()
        .map(|(id, _)| id)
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

#[cfg(test)]
mod tests {
    use super::{TOLD, Words, keep, last_told};
    use ade_platform::{Paths, fake::test_paths};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn state(name: &str) -> (PathBuf, Arc<dyn Paths>) {
        let root = std::env::temp_dir().join(format!("ade-menu-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let paths = test_paths(&root, "menu").unwrap();
        (root, paths)
    }

    fn assert_english(words: &Words) {
        assert_eq!(words.new_terminal, "New Terminal");
        assert_eq!(words.palette, "Command Palette…");
        assert_eq!(words.file, "File");
        assert_eq!(words.quit, "Quit adehq");
    }

    #[test]
    fn the_very_first_start_is_english() {
        let (root, paths) = state("first");
        assert_english(&last_told(Some(paths.as_ref())).unwrap());
        assert_english(&last_told(None).unwrap());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_words_last_told_stand_at_the_next_start() {
        let (root, paths) = state("told");
        let russian: Words =
            serde_json::from_str(include_str!("../../../ui/src/i18n/menu-bar/ru.json")).unwrap();
        keep(paths.as_ref(), &russian).unwrap();
        let next = last_told(Some(paths.as_ref())).unwrap();
        assert_eq!(next, russian);
        assert_eq!(next.new_terminal, "Новый терминал");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn words_that_do_not_fit_this_menu_give_way_to_english() {
        let (root, paths) = state("other");
        let file = paths.dirs().state.join(TOLD);
        paths.ensure_private_dir(&paths.dirs().state).unwrap();
        for told in ["", "{", r#"{"file":"Файл"}"#] {
            std::fs::write(&file, told).unwrap();
            assert_english(&last_told(Some(paths.as_ref())).unwrap());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
