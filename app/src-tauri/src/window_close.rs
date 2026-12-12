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
}

impl CloseRequests {
    pub fn ask_webview(&self, stopping: bool) -> bool {
        if stopping {
            return true;
        }
        let mut watcher = self.0.lock().expect("window close watcher poisoned");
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
}

#[tauri::command]
pub fn window_watch_close(state: State<'_, CloseRequests>, channel: Channel<()>) {
    *state.0.lock().expect("window close watcher poisoned") = Watcher {
        channel: Some(channel),
        request: CloseRequest::Idle,
    };
}

#[tauri::command]
pub fn window_close_response(state: State<'_, CloseRequests>, handled: bool) {
    state
        .0
        .lock()
        .expect("window close watcher poisoned")
        .request = if handled {
        CloseRequest::Answered
    } else {
        CloseRequest::Idle
    };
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

#[cfg(test)]
mod tests {
    use super::{CloseRequest, Duration, Instant};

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
}
