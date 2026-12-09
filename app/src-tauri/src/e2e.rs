//! Test builds only (cargo feature `e2e`, scripts/desktop-e2e.sh). The desktop e2e runs the built
//! window against a test core and drives it from inside: after the interface reports ready, the
//! script named by `ADE_E2E_SCRIPT` runs in the window and reports through the commands below.
//!
//! - `ADE_E2E_ROOT` and `ADE_E2E_INSTANCE`: the test core's `root_override` and
//!   `instance_suffix`, so the bridge never reaches the owner's core.
//! - `ADE_E2E_SHOT`: a program that writes a screenshot of the display to the path it is given.
//! - `ADE_E2E_OUT`: the directory for screenshots.

use std::path::PathBuf;
use std::process::Command;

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
        Ok(script) => {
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

#[tauri::command]
pub fn e2e_log(line: String) {
    println!("ADE_E2E {line}");
}

#[tauri::command]
pub fn e2e_finish(app: tauri::AppHandle, failures: u32) {
    println!("ADE_E2E finished failures={failures}");
    app.exit(if failures == 0 { 0 } else { 1 });
}

/// Writes `<ADE_E2E_OUT>/<name>.png` with the `ADE_E2E_SHOT` program; `false` when this run takes
/// no screenshots.
#[tauri::command]
pub async fn e2e_shot(name: String) -> Result<bool, String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(format!("invalid screenshot name {name:?}"));
    }
    let (Some(program), Some(out)) = (var("ADE_E2E_SHOT"), var("ADE_E2E_OUT")) else {
        return Ok(false);
    };
    let path = PathBuf::from(out).join(format!("{name}.png"));
    let status =
        tauri::async_runtime::spawn_blocking(move || Command::new(program).arg(path).status())
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(true)
    } else {
        Err(format!("the screenshot program failed ({status})"))
    }
}
