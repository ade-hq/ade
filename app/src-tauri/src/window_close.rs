use std::{
    sync::{Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use tauri::{State, Window, ipc::Channel};

use crate::bridge::Bridge;

#[derive(Default)]
pub struct CloseRequests(Mutex<Watcher>);

#[derive(Default)]
struct Watcher {
    channel: Option<Channel<()>>,
    asked_at: Option<Instant>,
}

impl CloseRequests {
    pub fn ask_webview(&self, stopping: bool) -> bool {
        if stopping {
            return true;
        }
        let mut watcher = self.0.lock().expect("window close watcher poisoned");
        let now = Instant::now();
        if watcher
            .asked_at
            .take()
            .is_some_and(|at| now.duration_since(at) <= Duration::from_secs(5))
        {
            // A repeated native close is an escape hatch when the renderer
            // never finished the request. Disconnect cancels any preparation.
            return false;
        }
        let sent = watcher
            .channel
            .as_ref()
            .is_some_and(|channel| channel.send(()).is_ok());
        watcher.asked_at = sent.then_some(now);
        sent
    }
}

#[tauri::command]
pub fn window_watch_close(state: State<'_, CloseRequests>, channel: Channel<()>) {
    *state.0.lock().expect("window close watcher poisoned") = Watcher {
        channel: Some(channel),
        asked_at: None,
    };
}

#[tauri::command]
pub async fn window_finish_close(
    window: Window,
    bridge: State<'_, Bridge>,
    close: State<'_, CloseRequests>,
    stop_core: bool,
) -> Result<(), String> {
    close
        .0
        .lock()
        .expect("window close watcher poisoned")
        .asked_at = None;
    if !stop_core {
        return window.destroy().map_err(|error| error.to_string());
    }

    let platform = bridge.platform().map_err(|error| format!("{error:?}"))?;
    // The UI's normal reconnect loop must not start a replacement as the old
    // core's connection closes. A subsequent ADE process gets a fresh bridge.
    bridge.closing_core.store(true, Ordering::Release);
    let stopped = tauri::async_runtime::spawn_blocking(move || {
        platform.lifetime.stop(ade_platform::DEFAULT_STOP_BUDGET)
    })
    .await;
    let result = match stopped {
        Ok(Ok(_)) => window.destroy().map_err(|error| error.to_string()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    if result.is_err() {
        bridge.closing_core.store(false, Ordering::Release);
    }
    result
}
