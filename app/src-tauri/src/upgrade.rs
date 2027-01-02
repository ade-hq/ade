//! The window's side of a core upgrade (ADE-10r). The window knows its own build id and asks the
//! `ade-core` beside it for its id (`ade-core --version`). It offers to restart a running core of
//! another build only when that sibling is from the window's own build, so a restart always ends
//! with a core the window matches. Anything else leaves the running core alone.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(not(feature = "e2e"))]
use ade_platform::ShutdownReady;
use ade_platform::portable::names::CORE_EXE;
use ade_platform::{Platform, without_console};
use serde::Serialize;

use crate::bridge::Bridge;
#[cfg(not(feature = "e2e"))]
use crate::bridge::{BridgeError, CoreStarts, StopTarget, shutdown_ready};

/// How long `ade-core --version` may take before the window counts the sibling as unusable.
pub(crate) const VERSION_BOUND: Duration = Duration::from_secs(5);

/// What `desktop_build` reports.
#[derive(Debug, Serialize)]
pub struct DesktopBuild {
    /// This window's build id.
    own: &'static str,
    /// A build outside the packaging script (`<version>-dev+unknown`).
    development: bool,
    /// The build id the `ade-core` beside this window reports; None when it is missing or silent.
    sibling: Option<String>,
}

/// The id after `ade-core ` on the first line of `ade-core --version`.
pub(crate) fn parse_version(output: &str) -> Option<String> {
    let id = output
        .lines()
        .next()?
        .trim()
        .strip_prefix("ade-core ")?
        .trim();
    (!id.is_empty()).then(|| id.to_owned())
}

/// Runs `<exe> --version` within `bound`; a run that fails or outlasts it gives None.
fn core_version(exe: &Path, bound: Duration) -> Option<String> {
    let mut command = Command::new(exe);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = without_console(&mut command).spawn().ok()?;
    let deadline = Instant::now() + bound;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(Some(_)) => return None,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut output = String::new();
    child.stdout.take()?.read_to_string(&mut output).ok()?;
    parse_version(&output)
}

fn sibling_build(platform: &Platform) -> Option<String> {
    let core = platform.paths.bundled_exe(CORE_EXE).ok()?;
    core_version(&core, VERSION_BOUND)
}

/// This window's build and its sibling core's, read again on every call: a package upgrade can
/// replace the sibling while the window runs.
#[tauri::command]
pub async fn desktop_build(bridge: tauri::State<'_, Bridge>) -> Result<DesktopBuild, ()> {
    let platform = bridge.platform().ok();
    let sibling = match platform {
        Some(platform) => tauri::async_runtime::spawn_blocking(move || sibling_build(&platform))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    Ok(DesktopBuild {
        own: ade_platform::build_id(),
        development: ade_platform::BUILD_RELEASE == "dev",
        sibling,
    })
}

/// Stops the recorded core and starts the one beside this window, which must report this
/// window's build first: otherwise nothing is stopped. The window asks the owner before it calls
/// this, and finishes the restart only on the new core's `welcome`.
#[cfg(not(feature = "e2e"))]
fn restart(
    platform: &Platform,
    starts: &CoreStarts,
    target: StopTarget,
    stopped: impl FnOnce(),
) -> Result<(), ade_platform::PlatformError> {
    let admission = starts.admit()?;
    let own = ade_platform::build_id();
    match sibling_build(platform) {
        Some(sibling) if sibling == own => {}
        found => {
            return Err(ade_platform::PlatformError::Conflict {
                what: "the core beside this window",
                reason: format!(
                    "this window is {own}, the core beside it reports {}",
                    found.as_deref().unwrap_or("no build")
                ),
            });
        }
    }
    let replacement = starts.begin_replacement(admission)?;
    replacement.stop(platform, target)?;
    stopped();
    replacement.start(platform)
}

/// Not in an e2e build: its test core belongs to the script, and the window has no way to stop it.
#[cfg(not(feature = "e2e"))]
#[tauri::command]
pub async fn core_restart(
    webview: tauri::Webview,
    bridge: tauri::State<'_, Bridge>,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<(), BridgeError> {
    let progress = progress.map(|id| id.channel_on::<_, Option<ShutdownReady>>(webview));
    let platform = bridge.platform()?;
    let lifetime = platform.lifetime.clone();
    let starts = bridge.core_starts.clone();
    let (target, watch) = StopTarget::watch();
    let (stopped, mut stop_done) = tokio::sync::oneshot::channel();
    let mut restarting = tauri::async_runtime::spawn_blocking(move || {
        restart(&platform, &starts, target, || {
            let _ = stopped.send(());
        })
    });
    let result = tokio::select! {
        biased;
        result = &mut restarting => result,
        _ = &mut stop_done => restarting.await,
        Some(status) = shutdown_ready(lifetime, watch) => {
            if let Some(progress) = &progress {
                let _ = progress.send(Some(status));
            }
            let _ = stop_done.await;
            if let Some(progress) = &progress {
                let _ = progress.send(None);
            }
            restarting.await
        }
    };
    result
        .map_err(BridgeError::unreachable)?
        .map_err(BridgeError::unreachable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_line_names_the_build() {
        assert_eq!(
            parse_version("ade-core 0.1.0-42+3c5e7a9b1d2f\n").as_deref(),
            Some("0.1.0-42+3c5e7a9b1d2f")
        );
        assert_eq!(parse_version("ade-core \n"), None);
        assert_eq!(parse_version("something else 0.1.0\n"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn a_missing_core_reports_no_build() {
        let missing = std::env::temp_dir().join(format!("ade-no-core-{}", std::process::id()));
        assert_eq!(core_version(&missing, VERSION_BOUND), None);
    }

    /// Without a sibling core of this window's build, a restart refuses before it stops
    /// anything. The test binary has no `ade-core` beside it.
    #[cfg(not(feature = "e2e"))]
    #[test]
    fn a_restart_without_a_matching_sibling_stops_nothing() {
        use ade_platform::fake::{self, FakeConfig};
        let root = std::env::temp_dir().join(format!("ade-desktop-restart-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (platform, _handle) = fake::platform(FakeConfig::new(&root)).unwrap();
        let refused = restart(
            &platform,
            &CoreStarts::default(),
            StopTarget::watch().0,
            || {},
        )
        .unwrap_err();
        assert!(
            matches!(refused, ade_platform::PlatformError::Conflict { .. }),
            "{refused:?}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
