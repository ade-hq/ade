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
use std::io::{BufRead, BufReader, Seek};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ade_platform::PlatformConfig;
use ade_platform::fake::notices::{NoticeDesktop, ShownNotice};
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
pub fn e2e_request_window_size(
    window: tauri::Window,
    width: u32,
    height: u32,
) -> Result<(), String> {
    window
        .set_size(tauri::LogicalSize::new(width, height))
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn e2e_finish(app: tauri::AppHandle, failures: u32) {
    println!("ADE_E2E finished failures={failures}");
    app.exit(if failures == 0 { 0 } else { 1 });
}

pub const WEBVIEW_FIXTURE_SCHEME: &str = "ade-e2e-webview";

pub fn webview_fixture() -> tauri::http::Response<&'static [u8]> {
    tauri::http::Response::builder()
        .header("Content-Type", "text/html; charset=utf-8")
        .body(b"<!doctype html><title>ADE WebView fixture</title>".as_slice())
        .expect("build the local WebView test document")
}

/// Exercise the same native evaluation and asynchronous polling used by Qwen,
/// on a local blank page without a vendor account or network requests.
#[tauri::command]
pub async fn e2e_hidden_webview(main: tauri::WebviewWindow) -> Result<(), String> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    use tokio::time;

    let window = WebviewWindowBuilder::new(
        main.app_handle(),
        "e2e-hidden-webview",
        WebviewUrl::CustomProtocol(
            format!("{WEBVIEW_FIXTURE_SCHEME}://localhost/")
                .parse()
                .expect("local WebView fixture URL"),
        ),
    )
    // Seatless Weston kiosk replaces the displayed surface tree for each new
    // standalone window. A transient keeps the main window in the active tree.
    .parent(&main)
    .map_err(|error| error.to_string())?
    .focused(false)
    .build()
    .map_err(|error| error.to_string())?;
    let result = async {
        time::timeout(Duration::from_secs(5), async {
            loop {
                if crate::qwen_console::evaluate::<String>(&window, "document.title".into())
                    .await
                    .as_deref()
                    == Some("ADE WebView fixture")
                {
                    break;
                }
                time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| "local WebView fixture did not load".to_owned())?;
        window.hide().map_err(|error| error.to_string())?;
        if window.is_visible().map_err(|error| error.to_string())? {
            return Err("native WebView did not hide".into());
        }
        let read = async {
            let started = crate::qwen_console::evaluate::<String>(
                &window,
                concat!(
                    "(() => { globalThis.adeProbe = 'waiting'; ",
                    "setTimeout(() => { globalThis.adeProbe = 'finished'; }, 50); ",
                    "return 'waiting'; })()"
                )
                .into(),
            )
            .await;
            if started.as_deref() != Some("waiting") {
                return Err("could not start JavaScript after hiding the native WebView".into());
            }
            loop {
                if crate::qwen_console::evaluate::<String>(&window, "globalThis.adeProbe".into())
                    .await
                    .as_deref()
                    == Some("finished")
                {
                    return match window.is_visible() {
                        Ok(false) => Ok(()),
                        _ => Err("native WebView was visible when the script finished".into()),
                    };
                }
                time::sleep(Duration::from_millis(100)).await;
            }
        };
        time::timeout(Duration::from_secs(5), read)
            .await
            .map_err(|_| {
                "asynchronous JavaScript did not finish in the hidden WebView".to_owned()
            })?
    }
    .await;
    let closed = window.destroy().map_err(|error| error.to_string());
    result.and(closed)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaintRegion {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
    background: [u8; 3],
    cell_width: usize,
    marker_width: usize,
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

/// The desktop's notification service of the notices run (ADE-452), on the session bus the script
/// gives this window.
static NOTICES: tokio::sync::OnceCell<NoticeDesktop> = tokio::sync::OnceCell::const_new();

fn notice_desktop() -> Result<&'static NoticeDesktop, String> {
    NOTICES
        .get()
        .ok_or_else(|| "the notification service is not started".to_owned())
}

#[tauri::command]
pub async fn e2e_notices_start() -> Result<(), String> {
    NOTICES
        .get_or_try_init(|| NoticeDesktop::start(None, &["actions", "body"]))
        .await
        .map(drop)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn e2e_notices() -> Result<Vec<ShownNotice>, String> {
    Ok(notice_desktop()?.shown())
}

#[tauri::command]
pub async fn e2e_press_notice(id: u32, token: Option<String>) -> Result<(), String> {
    notice_desktop()?
        .press(id, token.as_deref())
        .await
        .map_err(|error| error.to_string())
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
            let file = File::open(&path).map_err(|error| error.to_string())?;
            check_terminal_paint(BufReader::new(file), region)?;
        }
        Ok(true)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn check_terminal_paint(image: impl BufRead + Seek, region: PaintRegion) -> Result<(), String> {
    let mut decoder = png::Decoder::new(image);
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
    let height = region.bottom - region.top;
    let width = region.right - region.left;
    if region.cell_width == 0
        || region.marker_width < region.cell_width
        || region.marker_width >= width - 1
    {
        return Err("fixture marker does not fit inside the terminal paint region".into());
    }

    let mut pixels = 0;
    let mut first_row = height;
    let mut last_row = 0;
    let mut first_column = width;
    let mut last_column = 0;
    let differs_from_background = |pixel: &[u8], threshold| {
        region
            .background
            .iter()
            .zip(pixel)
            .any(|(&background, &value)| background.abs_diff(value) > threshold)
    };
    for y in 0..region.bottom {
        let row = reader
            .next_row()
            .map_err(|error| error.to_string())?
            .ok_or("the screenshot ended inside the terminal paint region")?;
        if y < region.top {
            continue;
        }
        let sample = &row.data()[region.left * channels..region.right * channels];
        let (marker, blank) = sample.split_at(region.marker_width * channels);
        // Allow one column of glyph bleed before checking the blank terminal cells.
        if let Some((offset, pixel)) = blank
            .chunks_exact(channels)
            .enumerate()
            .skip(1)
            .find(|(_, pixel)| differs_from_background(pixel, 4))
        {
            let row = y - region.top;
            let column = region.marker_width + offset;
            return Err(format!(
                "terminal paint region has unexpected pixels after the marker (row {row}, column {column}, RGB {:?})",
                &pixel[..3]
            ));
        }
        for (x, pixel) in marker.chunks_exact(channels).enumerate() {
            if differs_from_background(pixel, 40) {
                pixels += 1;
                first_row = first_row.min(y - region.top);
                last_row = y - region.top;
                first_column = first_column.min(x);
                last_column = last_column.max(x);
            }
        }
    }
    if pixels < 10 {
        return Err(format!(
            "fixture text did not paint ({pixels} contrasting pixels)"
        ));
    }
    // The glyphs span the first and last marker cells and the middle of the row,
    // with vertical padding at both edges. A clipped glyph band can still exceed 10 pixels.
    if first_column >= region.cell_width
        || last_column < region.marker_width - region.cell_width
        || first_row == 0
        || first_row > height / 3
        || last_row < height * 2 / 3
        || last_row == height - 1
    {
        return Err(format!(
            "fixture marker is misaligned ({pixels} contrasting pixels, rows {first_row}..={last_row}, columns {first_column}..={last_column})"
        ));
    }
    println!("ADE_E2E terminal paint: {pixels} contrasting pixels");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{PaintRegion, check_terminal_paint};

    fn check_crop(image: &[u8], width: usize, marker_width: usize) -> Result<(), String> {
        check_terminal_paint(
            Cursor::new(image),
            PaintRegion {
                left: 0,
                top: 0,
                right: width,
                bottom: 17,
                background: [17, 21, 33],
                cell_width: 7,
                marker_width,
            },
        )
    }

    #[test]
    fn accepts_marker_rows_from_ade_50_proof() {
        // Artifact 16345831585: the 20 launch crops are pixel-identical, as are the
        // 20 switch crops. Keep one lossless representative of each logged rectangle.
        check_crop(
            include_bytes!("fixtures/terminal-paint/proof-1440.png"),
            769,
            140,
        )
        .unwrap();
        let phone = include_bytes!("fixtures/terminal-paint/proof-390.png");
        check_crop(phone, 280, 140).unwrap();

        // The last glyph reaches column 139. Count it as bleed from a narrower marker band.
        check_crop(phone, 280, 139).unwrap();
        assert_eq!(
            check_crop(phone, 280, 138).unwrap_err(),
            "terminal paint region has unexpected pixels after the marker (row 12, column 139, RGB [243, 244, 248])"
        );
    }

    #[test]
    fn rejects_both_archived_rows_outside_the_terminal() {
        // The launch rectangle (594,407)..(1363,424) reproduces the old counts of
        // 12042 and 95 respectively in the archived 1440 px captures.
        for crop in [
            &include_bytes!("fixtures/terminal-paint/run-48419336572.png")[..],
            &include_bytes!("fixtures/terminal-paint/run-48422794057.png")[..],
        ] {
            assert_eq!(
                check_crop(crop, 769, 140).unwrap_err(),
                "terminal paint region has unexpected pixels after the marker (row 0, column 141, RGB [25, 30, 42])"
            );
        }
    }

    #[test]
    fn rejects_a_clipped_marker_on_the_terminal_background() {
        // The second archive also contains the marker lower in the image. Starting
        // at y=753 catches just the first two glyph scanlines over a valid background.
        let error = check_crop(
            include_bytes!("fixtures/terminal-paint/clipped-marker.png"),
            769,
            140,
        )
        .unwrap_err();
        assert!(error.starts_with("fixture marker is misaligned"), "{error}");
    }
}
