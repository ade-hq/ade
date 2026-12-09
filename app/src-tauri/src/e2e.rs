//! Test builds only (cargo feature `e2e`, scripts/desktop-e2e.sh). The desktop e2e runs the built
//! window against a test core and drives it from inside: after the interface reports ready, the
//! script named by `ADE_E2E_SCRIPT` runs in the window and reports through the commands below.
//!
//! - `ADE_E2E_ROOT` and `ADE_E2E_INSTANCE`: the test core's `root_override` and
//!   `instance_suffix`, so the bridge never reaches the owner's core.
//! - `ADE_E2E_SHOT`: a program that writes a screenshot of the display to the path it is given.
//! - `ADE_E2E_OUT`: the directory for screenshots, and `lan/` in it for the notes the window and
//!   the second browser of the LAN run exchange (`e2e_note`, `e2e_wait`).
//!
//! The header's window actions are recorded for the scenario (`e2e_window_actions`), and a close
//! request is recorded and refused, so the run goes on and ends with `e2e_finish`.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ade_platform::PlatformConfig;
use tauri::Manager;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

pub fn platform_config() -> PlatformConfig {
    match (var("ADE_E2E_ROOT"), var("ADE_E2E_INSTANCE")) {
        (Some(root), Some(suffix)) => PlatformConfig {
            root_override: Some(PathBuf::from(root)),
            instance_suffix: Some(suffix),
            ..PlatformConfig::default()
        },
        _ => {
            eprintln!("ADE_E2E needs ADE_E2E_ROOT and ADE_E2E_INSTANCE");
            std::process::exit(2);
        }
    }
}

/// Runs the scenario in the window that reported ready.
pub fn start(webview: &tauri::Webview) {
    let Some(path) = var("ADE_E2E_SCRIPT") else {
        return;
    };
    match std::fs::read_to_string(&path) {
        Ok(mut script) => {
            if var("ADE_E2E_SHOT").is_none() {
                script.insert_str(0, "window.ADE_RENDERER = 'dom';\n");
            }
            if let Err(error) = webview.eval(script) {
                println!("ADE_E2E fail script: {error}");
                webview.app_handle().exit(1);
            }
        }
        Err(error) => {
            println!("ADE_E2E fail script {path}: {error}");
            webview.app_handle().exit(1);
        }
    }
}

/// The window actions the header asked for, in order, until the scenario reads them.
static WINDOW_ACTIONS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

pub fn window_action(action: &'static str) {
    println!("ADE_E2E window {action}");
    WINDOW_ACTIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(action);
}

/// The window got a close request, from the header's button or from the compositor.
pub fn close_requested(api: &tauri::CloseRequestApi) {
    api.prevent_close();
    window_action("close-requested");
}

/// The window actions since the last call, in order.
#[tauri::command]
pub fn e2e_window_actions() -> Vec<&'static str> {
    std::mem::take(
        &mut *WINDOW_ACTIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    )
}

#[tauri::command]
pub fn e2e_log(line: String) {
    println!("ADE_E2E {line}");
}

#[tauri::command]
pub fn e2e_finish(app: tauri::AppHandle, failures: u32) {
    println!("ADE_E2E finished failures={failures}");
    app.exit(if failures == 0 { 0 } else { 1 });
}

#[derive(serde::Deserialize)]
pub struct PaintRegion {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

fn checked_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(format!("invalid e2e name {name:?}"));
    }
    Ok(())
}

fn notes() -> Result<PathBuf, String> {
    var("ADE_E2E_OUT")
        .map(|out| PathBuf::from(out).join("lan"))
        .ok_or_else(|| "ADE_E2E_OUT is not set".to_owned())
}

/// Writes `<ADE_E2E_OUT>/lan/<name>` whole: a temporary file renamed into place, so the other side
/// never reads half of it.
#[tauri::command]
pub fn e2e_note(name: String, text: String) -> Result<(), String> {
    checked_name(&name)?;
    let directory = notes()?;
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let temporary = directory.join(format!(".{name}.tmp"));
    std::fs::write(&temporary, text).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, directory.join(name)).map_err(|error| error.to_string())
}

/// Waits up to `timeout_ms` for `<ADE_E2E_OUT>/lan/<name>` and returns its text.
#[tauri::command]
pub async fn e2e_wait(name: String, timeout_ms: u64) -> Result<String, String> {
    checked_name(&name)?;
    let path = notes()?.join(&name);
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    tauri::async_runtime::spawn_blocking(move || {
        loop {
            if let Ok(text) = std::fs::read_to_string(&path) {
                return Ok(text);
            }
            if Instant::now() >= end {
                return Err(format!("no note {name} within {timeout_ms} ms"));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Writes the screenshot and, when requested, checks that the fixture's terminal row painted.
/// Returns `false` when this run takes no screenshots.
#[tauri::command]
pub async fn e2e_shot(name: String, paint_region: Option<PaintRegion>) -> Result<bool, String> {
    checked_name(&name)?;
    let (Some(program), Some(out)) = (var("ADE_E2E_SHOT"), var("ADE_E2E_OUT")) else {
        return Ok(false);
    };
    let path = PathBuf::from(out).join(format!("{name}.png"));
    tauri::async_runtime::spawn_blocking(move || {
        let status = Command::new(program)
            .arg(&path)
            .status()
            .map_err(|error| error.to_string())?;
        if !status.success() {
            return Err(format!("the screenshot program failed ({status})"));
        }
        if let Some(region) = paint_region {
            check_terminal_paint(&path, region)?;
        }
        Ok(true)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn check_terminal_paint(path: &Path, region: PaintRegion) -> Result<(), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let channels = match reader.output_color_type().0 {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        color => return Err(format!("unexpected screenshot color type {color:?}")),
    };
    if region.left >= region.right
        || region.top >= region.bottom
        || region.right > reader.info().width as usize
        || region.bottom > reader.info().height as usize
    {
        return Err("terminal paint region is outside the screenshot".into());
    }
    let mut pixels = 0;
    let mut corner = [0_u8; 3];
    for y in 0..region.bottom {
        let row = reader
            .next_row()
            .map_err(|error| error.to_string())?
            .ok_or("the screenshot ended inside the terminal paint region")?;
        if y >= region.top {
            let sample = &row.data()[region.left * channels..region.right * channels];
            if y == region.top {
                corner.copy_from_slice(&sample[..3]);
            }
            pixels += sample
                .chunks_exact(channels)
                .filter(|pixel| {
                    corner
                        .iter()
                        .zip(pixel.iter())
                        .any(|(&start, &value)| start.abs_diff(value) > 40)
                })
                .count();
        }
    }
    if pixels < 10 {
        return Err(format!(
            "fixture text did not paint ({pixels} contrasting pixels)"
        ));
    }
    println!("ADE_E2E terminal paint: {pixels} contrasting pixels");
    Ok(())
}
