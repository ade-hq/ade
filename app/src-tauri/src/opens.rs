//! A press on a desktop notice brings its row's address here, from the running core or from the
//! arguments this process was started with. The page opens the address; the window comes forward.
//! On macOS the page also counts the rows that wait for the owner on the Dock icon.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ade_platform::{DOCK_BADGE, Opening};
use tauri::{AppHandle, Manager, State, WebviewWindow, ipc::Channel};

use crate::bridge::Bridge;

#[derive(Default)]
pub struct Opens(Mutex<Page>);

#[derive(Default)]
struct Page {
    channel: Option<Channel<String>>,
    /// Came before the page listened. Only the last press counts.
    waiting: Option<String>,
}

impl Opens {
    fn page(&self) -> MutexGuard<'_, Page> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn give(&self, address: String) {
        let mut page = self.page();
        let sent = page
            .channel
            .as_ref()
            .is_some_and(|channel| channel.send(address.clone()).is_ok());
        if !sent {
            page.waiting = Some(address);
        }
    }
}

#[tauri::command]
pub fn window_watch_opens(state: State<'_, Opens>, channel: Channel<String>) {
    // Sent under the lock, so that a press coming now stays the last one.
    let mut page = state.page();
    if let Some(address) = page.waiting.take()
        && channel.send(address.clone()).is_err()
    {
        page.waiting = Some(address);
    }
    page.channel = Some(channel);
}

/// Takes the addresses meant for ADE's window from now on. `true` when this process was started on
/// one and a running window has taken it: this process has nothing left to show.
pub fn serve(app: &AppHandle, started_on: Option<Opening>) -> bool {
    let Ok(platform) = app.state::<Bridge>().platform() else {
        return false;
    };
    let window = app.clone();
    let handed_over = tauri::async_runtime::block_on(
        platform
            .desktop
            .serve_window(started_on.as_ref(), move |opening| open(&window, opening)),
    );
    if let Some(opening) = started_on.filter(|_| !handed_over) {
        // GTK itself uses the token of a start when the window first shows.
        app.state::<Opens>().give(opening.address);
    }
    handed_over
}

fn open(app: &AppHandle, opening: Opening) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    app.state::<Opens>().give(opening.address);
    // The row is open whether or not the desktop lets the window forward.
    let _ = app.run_on_main_thread(move || ade_platform::raise_window!(window, opening.token));
    true
}

/// Shows `count` on the Dock icon, or no badge at 0 (platform.md 17.1). Elsewhere it sets nothing.
#[tauri::command]
pub fn window_badge(window: WebviewWindow, count: u32) {
    if DOCK_BADGE {
        let _ = window.set_badge_count((count > 0).then_some(i64::from(count)));
    }
}
