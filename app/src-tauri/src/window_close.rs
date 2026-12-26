use std::error::Error;
use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};
use std::{
    future::Future,
    time::{Duration, Instant},
};

use ade_platform::{APP_OUTLIVES_WINDOW, ShutdownReady};
use tauri::{AppHandle, Manager, RunEvent, State, Window, ipc::Channel};

use crate::{
    bridge::{Bridge, StopTarget, shutdown_ready},
    window_frame,
};

/// A quit this soon after a close request that the page has not answered joins that request, as a
/// double Cmd+Q or the Dock's «Quit» right after it does; a later one passes a page that does not
/// answer (core-ipc 4.10).
const QUIT_JOINS_REQUEST: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct CloseRequests {
    watcher: Mutex<Watcher>,
    /// The app was told to quit and ends once its window has closed (core-ipc 4.10).
    quitting: AtomicBool,
}

#[derive(Default)]
struct Watcher {
    channel: Option<Channel<()>>,
    request: CloseRequest,
}

#[derive(Default)]
enum CloseRequest {
    #[default]
    Idle,
    Awaiting(Instant),
    Answered,
}

impl CloseRequest {
    fn may_close(&self, now: Instant) -> bool {
        matches!(self, Self::Awaiting(at) if now.duration_since(*at) <= Duration::from_secs(5))
    }

    /// The page was asked less than `QUIT_JOINS_REQUEST` ago and has not answered yet.
    fn is_fresh(&self, now: Instant) -> bool {
        matches!(self, Self::Awaiting(at) if now.duration_since(*at) < QUIT_JOINS_REQUEST)
    }
}

impl CloseRequests {
    fn watcher(&self) -> MutexGuard<'_, Watcher> {
        self.watcher.lock().expect("window close watcher poisoned")
    }

    pub fn ask_webview(&self, stopping: bool) -> bool {
        if stopping {
            return true;
        }
        let mut watcher = self.watcher();
        let now = Instant::now();
        if matches!(watcher.request, CloseRequest::Answered) {
            return true;
        }
        if watcher.request.may_close(now) {
            // A second close is the escape hatch for an unresponsive renderer.
            // Once it answers, let it finish or cancel the current close.
            watcher.request = CloseRequest::Idle;
            return false;
        }
        let sent = watcher
            .channel
            .as_ref()
            .is_some_and(|channel| channel.send(()).is_ok());
        watcher.request = if sent {
            CloseRequest::Awaiting(now)
        } else {
            CloseRequest::Idle
        };
        sent
    }

    fn respond(&self, handled: bool) {
        self.watcher().request = if handled {
            CloseRequest::Answered
        } else {
            CloseRequest::Idle
        };
        if !handled {
            // The window stays, so the quit that asked for its close is over too.
            self.quitting.store(false, Ordering::Release);
        }
    }

    /// Marks the app as quitting. True when the window is to be asked to close now; false when its
    /// page was just asked and has not answered, since a second close would pass that page by.
    fn begin_quit(&self, now: Instant) -> bool {
        self.quitting.store(true, Ordering::Release);
        !self.watcher().request.is_fresh(now)
    }

    /// Whether the app goes on without a window, given whether this OS lets it.
    fn outlives_window(&self, outlives: bool) -> bool {
        outlives && !self.quitting.load(Ordering::Acquire)
    }

    /// Forgets the window that closed: the next one watches for its own close.
    fn reset(&self) {
        *self.watcher() = Watcher::default();
        self.quitting.store(false, Ordering::Release);
    }
}

/// Closes the window before the app quits, so that the owner's choice for a close holds for a quit
/// (core-ipc 4.10). True when no window is open: the choice was made when it closed.
fn may_quit(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return true;
    };
    if !app.state::<CloseRequests>().begin_quit(Instant::now()) {
        // The close under way ends the app once the page has answered it.
        return false;
    }
    // A question of the window cannot be answered in the Dock.
    let _ = window.unminimize();
    // Emits CloseRequested first, as the close button does.
    window.close().is_err()
}

pub fn watch_quit(app: &AppHandle) {
    let handle = app.clone();
    if let Err(error) = ade_platform::on_quit_request(move || may_quit(&handle)) {
        // The app still quits; it only does not ask.
        eprintln!("Could not watch for a quit: {error}");
    }
}

/// The part of the app's life after its window: it stays in the Dock, opens the window again from
/// there, and ends when it was told to quit (platform.md 8).
pub fn run_event(app: &AppHandle, event: &RunEvent) {
    let requests = app.state::<CloseRequests>();
    // Only the end of the last window carries no code.
    if let RunEvent::ExitRequested { code, api, .. } = event
        && code.is_none()
        && requests.outlives_window(APP_OUTLIVES_WINDOW)
    {
        api.prevent_exit();
    }
    if let Some(visible) = ade_platform::dock_click!(event) {
        open_from_dock(app, visible);
    }
}

fn open_from_dock(app: &AppHandle, visible: bool) {
    if let Some(window) = app.get_webview_window("main") {
        if !visible {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        return;
    }
    if let Err(error) = open_closed(app) {
        eprintln!("Could not open the window: {error}");
    }
}

/// Opens the window again after it closed to the Dock, for a click in the Dock and for an item of
/// the application menu alike (platform.md 8).
pub(crate) fn open_closed(app: &AppHandle) -> Result<(), Box<dyn Error>> {
    app.state::<CloseRequests>().reset();
    // A close that stopped the core also kept the closing window from starting it again.
    let bridge = app.state::<Bridge>();
    bridge
        .core_starts
        .closing_core
        .store(false, Ordering::Release);
    window_frame::open_waiting(app)
}

#[tauri::command]
pub fn window_watch_close(state: State<'_, CloseRequests>, channel: Channel<()>) {
    *state.watcher() = Watcher {
        channel: Some(channel),
        request: CloseRequest::Idle,
    };
}

#[tauri::command]
pub fn window_close_response(state: State<'_, CloseRequests>, handled: bool) {
    state.respond(handled);
}

async fn ready_to_close(
    stopping: impl Future<Output = Result<(), String>>,
    ready: impl Future<Output = Option<ShutdownReady>>,
) -> Result<(), String> {
    tokio::select! {
        biased;
        result = stopping => result,
        Some(_) = ready, if false => Ok(()),
    }
}

#[tauri::command]
pub async fn window_finish_close(
    window: Window,
    bridge: State<'_, Bridge>,
    close: State<'_, CloseRequests>,
    stop_core: bool,
) -> Result<(), String> {
    window_close_response(close, true);
    if !stop_core {
        return window.destroy().map_err(|error| error.to_string());
    }

    let closing = bridge
        .core_starts
        .begin_close()
        .map_err(|error| error.to_string())?;
    let platform = bridge.platform().map_err(|error| format!("{error:?}"))?;
    let lifetime = platform.lifetime.clone();
    let stop = closing.stopper();
    let (target, watch) = StopTarget::watch();
    let stopping = tauri::async_runtime::spawn_blocking(move || stop(&platform, target));
    ready_to_close(
        async {
            stopping
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())
        },
        shutdown_ready(lifetime, watch),
    )
    .await?;
    window.destroy().map_err(|error| error.to_string())?;
    closing.keep_closed();
    Ok(())
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn ade_971_window_closes_while_the_old_process_is_still_waiting() {
        tokio::time::timeout(
            Duration::from_secs(1),
            ready_to_close(
                std::future::pending(),
                std::future::ready(Some(ShutdownReady {
                    held_client: Some("claude_code".into()),
                })),
            ),
        )
        .await
        .expect("the window can close while the process is still running")
        .unwrap();
    }

    #[tokio::test]
    async fn ade_971_stop_error_keeps_the_window_open() {
        let failed = ready_to_close(
            std::future::ready(Err("could not stop".into())),
            std::future::ready(None),
        )
        .await;
        assert_eq!(failed, Err("could not stop".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseRequest, CloseRequests, Duration, Instant, Ordering};

    #[test]
    fn repeated_window_close_is_only_a_fallback_for_an_unanswered_request() {
        let requested_at = Instant::now();
        let second_click = requested_at + Duration::from_secs(2);
        assert!(CloseRequest::Awaiting(requested_at).may_close(second_click));
        assert!(
            !CloseRequest::Awaiting(requested_at).may_close(requested_at + Duration::from_secs(6))
        );
        assert!(!CloseRequest::Answered.may_close(second_click));
        assert!(!CloseRequest::Idle.may_close(second_click));
    }

    #[test]
    fn the_app_outlives_its_window_until_it_is_told_to_quit() {
        let requests = CloseRequests::default();
        assert!(requests.outlives_window(true));
        assert!(!requests.outlives_window(false));
        requests.quitting.store(true, Ordering::Release);
        assert!(!requests.outlives_window(true));
        requests.respond(true);
        assert!(!requests.outlives_window(true), "the window is closing");
    }

    #[test]
    fn keeping_the_window_takes_the_quit_back() {
        let requests = CloseRequests::default();
        requests.quitting.store(true, Ordering::Release);
        requests.respond(true);
        requests.respond(false);
        assert!(requests.outlives_window(true));
    }

    #[test]
    fn a_window_opened_again_can_close_before_its_page_watches() {
        let requests = CloseRequests::default();
        requests.respond(true);
        assert!(requests.ask_webview(false), "the first window is closing");
        requests.reset();
        assert!(!requests.ask_webview(false));
    }

    #[test]
    fn a_second_quit_before_the_answer_waits_for_the_page() {
        let requests = CloseRequests::default();
        let asked = Instant::now();
        requests.watcher().request = CloseRequest::Awaiting(asked);
        assert!(!requests.begin_quit(asked + Duration::from_millis(300)));
        assert!(!requests.outlives_window(true), "the app still quits");
        assert!(
            requests
                .watcher()
                .request
                .may_close(asked + Duration::from_secs(3)),
            "the request keeps the time it was made"
        );
        requests.respond(true);
        assert!(requests.begin_quit(asked + Duration::from_millis(600)));
        assert!(requests.ask_webview(false), "the question stays");
        assert!(requests.ask_webview(true), "the stop under way goes on");
    }

    #[test]
    fn a_quit_still_closes_a_window_whose_page_does_not_answer() {
        let requests = CloseRequests::default();
        let asked = Instant::now();
        requests.watcher().request = CloseRequest::Awaiting(asked);
        let again = asked + Duration::from_secs(3);
        assert!(requests.begin_quit(again));
        assert!(requests.watcher().request.may_close(again));
        assert!(!requests.outlives_window(true));
    }
}
