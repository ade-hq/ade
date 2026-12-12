use std::sync::{Mutex, atomic::Ordering};

use tauri::{State, Window, ipc::Channel};

use crate::bridge::Bridge;

#[derive(Default)]
pub struct CloseRequests(Mutex<Option<Channel<()>>>);

impl CloseRequests {
    pub fn ask_webview(&self) -> bool {
        self.0
            .lock()
            .expect("window close watcher poisoned")
            .as_ref()
            .is_some_and(|watcher| watcher.send(()).is_ok())
    }
}

#[tauri::command]
pub fn window_watch_close(state: State<'_, CloseRequests>, channel: Channel<()>) {
    *state.0.lock().expect("window close watcher poisoned") = Some(channel);
}

#[tauri::command]
pub async fn window_finish_close(
    window: Window,
    bridge: State<'_, Bridge>,
    stop_core: bool,
) -> Result<(), String> {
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
