//! The desktop owns each Qwen console and samples it independently of the Limits page.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Manager, Url, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window,
    utils::config::BackgroundThrottlingPolicy,
    webview::{NewWindowResponse, PageLoadEvent},
};
use tokio::{io::AsyncWriteExt, sync::Notify, time};
use uuid::Uuid;

use crate::{Bridge, frames};

const CONSOLE: &str =
    "https://modelstudio.console.alibabacloud.com/ap-southeast-1/subscription/token-plan/personal";
const LABEL: &str = "qwen-console-";
const PAGE_PROBE: &str = include_str!("qwen_console.js");
const TICK: Duration = Duration::from_secs(20);
const HOUR: Duration = Duration::from_secs(3600);
const PROBE_TIMEOUT: Duration = Duration::from_secs(13);

#[derive(Default)]
pub struct Consoles {
    wake: Arc<Notify>,
    opening: tokio::sync::Mutex<()>,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Report {
    Closed,
    Loading,
    SignIn,
    Unavailable,
    Month {
        used_percent: f64,
        resets_at_ms: i64,
        read_at_ms: i64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum PageResult {
    Unavailable,
    SignIn,
    Month {
        used_percent: f64,
        resets_at_ms: i64,
    },
}

#[derive(Default)]
struct Slot {
    last_probe: Option<Instant>,
    last_report: Option<Report>,
    sent: Option<(Report, Instant)>,
    login_page: bool,
}

fn account(label: &str) -> Option<Uuid> {
    label.strip_prefix(LABEL)?.parse().ok()
}

fn vendor_page(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| host == "alibabacloud.com" || host.ends_with(".alibabacloud.com"))
}

fn login_page(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("account.alibabacloud.com" | "passport.alibabacloud.com" | "signin.alibabacloud.com")
    )
}

fn main_view(view: &Webview) -> Result<(), &'static str> {
    if view.label() == "main" {
        Ok(())
    } else {
        Err("main_window_required")
    }
}

#[tauri::command]
pub async fn open_qwen_console(
    webview: Webview,
    app: AppHandle,
    state: tauri::State<'_, Consoles>,
    account_id: String,
    title: String,
) -> Result<(), &'static str> {
    main_view(&webview)?;
    let id: Uuid = account_id.parse().map_err(|_| "invalid_account")?;
    let label = format!("{LABEL}{id}");
    let _opening = state.opening.lock().await;
    let show = |window: &WebviewWindow| {
        window.show()?;
        window.unminimize()?;
        window.set_focus()
    };
    if let Some(window) = app.get_webview_window(&label) {
        let home: Url = CONSOLE.parse().expect("Qwen console URL");
        if window.url().is_ok_and(|url| {
            !login_page(&url)
                && (url.origin() != home.origin()
                    || !url
                        .path()
                        .starts_with("/ap-southeast-1/subscription/token-plan"))
        }) {
            window.navigate(home).map_err(|_| "window_unavailable")?;
        }
        return show(&window).map_err(|_| "window_unavailable");
    }

    let wake = state.wake.clone();
    let current_app = app.clone();
    let current_label = label.clone();
    let builder = WebviewWindowBuilder::new(
        &app,
        label,
        WebviewUrl::External(CONSOLE.parse().expect("Qwen console URL")),
    )
    .title(title)
    .inner_size(1060.0, 760.0)
    .skip_taskbar(true)
    .on_navigation(vendor_page)
    .on_new_window(move |url, _| {
        // Alibaba's links can ask for a new tab. Keep sign-in in the same profile.
        if vendor_page(&url) && login_page(&url) {
            let app = current_app.clone();
            let label = current_label.clone();
            let _ = current_app.run_on_main_thread(move || {
                if let Some(window) = app.get_webview_window(&label) {
                    let _ = window.navigate(url);
                }
            });
        }
        NewWindowResponse::Deny
    })
    .on_page_load(move |_, event| {
        if event.event() == PageLoadEvent::Finished {
            wake.notify_one();
        }
    });

    let builder = match ade_platform::webview_profile() {
        ade_platform::WebviewProfile::Identifier => builder
            .profile_identifier(*id.as_bytes())
            .background_throttling(BackgroundThrottlingPolicy::Disabled),
        ade_platform::WebviewProfile::Directory => builder.data_directory(
            app.path()
                .app_local_data_dir()
                .map_err(|_| "window_unavailable")?
                .join("qwen-console")
                .join(id.to_string()),
        ),
        ade_platform::WebviewProfile::Unsupported => return Err("qwen_requires_macos_14"),
    };

    builder.build().map_err(|_| "window_unavailable")?;
    state.wake.notify_one();
    Ok(())
}

#[tauri::command]
pub fn refresh_qwen_consoles(webview: Webview, state: tauri::State<'_, Consoles>) {
    if main_view(&webview).is_ok() {
        state.wake.notify_one();
    }
}

pub fn window_destroyed(window: &Window) {
    if account(window.label()).is_some() {
        window.state::<Consoles>().wake.notify_one();
    } else if window.label() == "main" {
        for (label, console) in window.app_handle().webview_windows() {
            if account(&label).is_some() {
                let _ = console.close();
            }
        }
    }
}

pub fn start(app: &AppHandle) {
    let app = app.clone();
    let wake = app.state::<Consoles>().wake.clone();
    tauri::async_runtime::spawn(async move {
        let mut slots: HashMap<Uuid, Slot> = HashMap::new();
        loop {
            let _ = time::timeout(TICK, wake.notified()).await;
            let windows: HashMap<_, _> = app
                .webview_windows()
                .into_iter()
                .filter_map(|(label, window)| Some((account(&label)?, window)))
                .collect();
            for &id in windows.keys() {
                slots.entry(id).or_default();
            }
            for (&id, slot) in &mut slots {
                let report = match windows.get(&id) {
                    Some(window) => sample(window, slot).await,
                    None => Report::Closed,
                };
                if slot.sent.as_ref().is_some_and(|(sent, at)| {
                    report == *sent && (report == Report::Closed || at.elapsed() < TICK)
                }) || (report == Report::Closed && slot.sent.is_none())
                {
                    continue;
                }
                if send(&app, id, &report).await {
                    slot.sent = Some((report, Instant::now()));
                }
            }
            slots.retain(|id, slot| {
                windows.contains_key(id)
                    || slot.sent.as_ref().is_some_and(|(report, at)| {
                        *report != Report::Closed && at.elapsed() < Duration::from_secs(90)
                    })
                    || slot.last_probe.is_some_and(|at| at.elapsed() < HOUR)
            });
        }
    });
}

async fn evaluate<T: DeserializeOwned>(window: &WebviewWindow, script: String) -> Option<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    window
        .eval_with_callback(script, move |payload| {
            if let Ok(mut sender) = tx.lock()
                && let Some(sender) = sender.take()
            {
                let _ = sender.send(payload);
            }
        })
        .ok()?;
    let result = time::timeout(Duration::from_secs(2), rx).await.ok()?.ok()?;
    if result.len() > 512 {
        return None;
    }
    serde_json::from_str(&result).ok()
}

async fn sample(window: &WebviewWindow, slot: &mut Slot) -> Report {
    if window.url().is_ok_and(|url| login_page(&url)) {
        slot.login_page = true;
        slot.last_report = None;
        return Report::SignIn;
    }
    let due = slot.login_page || slot.last_probe.is_none_or(|at| at.elapsed() >= HOUR);
    let inspect = format!("({PAGE_PROBE})(false)");
    match evaluate::<String>(window, inspect).await.as_deref() {
        Some("ready") if due => {
            slot.login_page = false;
            let previous = slot.last_probe.replace(Instant::now());
            let start = format!("({PAGE_PROBE})(true)");
            match evaluate::<String>(window, start).await.as_deref() {
                Some("started") => {}
                Some(_) => {
                    slot.last_probe = previous;
                    return Report::Loading;
                }
                None => return slot.last_report.clone().unwrap_or(Report::Unavailable),
            }
            let result = time::timeout(PROBE_TIMEOUT, result(window))
                .await
                .ok()
                .flatten();
            let report = match result {
                Some(PageResult::SignIn) => Report::SignIn,
                Some(PageResult::Month {
                    used_percent,
                    resets_at_ms,
                }) => Report::Month {
                    used_percent,
                    resets_at_ms,
                    read_at_ms: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .ok()
                        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
                        .unwrap_or_default(),
                },
                _ => Report::Unavailable,
            };
            slot.last_report = Some(report.clone());
            report
        }
        Some("sign_in") => {
            slot.login_page = true;
            slot.last_report = None;
            Report::SignIn
        }
        Some("ready") => slot.last_report.clone().unwrap_or(Report::Loading),
        None if slot.last_probe.is_some_and(|at| at.elapsed() < 2 * HOUR) => {
            slot.last_report.clone().unwrap_or(Report::Loading)
        }
        None if slot.last_probe.is_none() => Report::Loading,
        None => Report::Unavailable,
        Some("loading") => Report::Loading,
        Some(_) => Report::Unavailable,
    }
}

async fn result(window: &WebviewWindow) -> Option<PageResult> {
    loop {
        let value = evaluate::<Option<PageResult>>(
            window,
            "globalThis.__adeQwenRead?.result ?? null".into(),
        )
        .await?;
        if value.is_some() {
            return value;
        }
        time::sleep(Duration::from_millis(200)).await;
    }
}

async fn send(app: &AppHandle, id: Uuid, report: &Report) -> bool {
    let Ok(platform) = app.state::<Bridge>().platform() else {
        return false;
    };
    let exchange = async {
        let mut stream = platform
            .ipc
            .connect(Duration::from_secs(2))
            .await
            .ok()?
            .stream;
        for (request, reply) in [
            (
                json!({
                    "t": "hello",
                    "protocol": {"versions": [1]},
                    "client": {"name": "ade-desktop", "version": env!("CARGO_PKG_VERSION")},
                    "features": ["accounts"],
                }),
                "welcome",
            ),
            (
                json!({
                    "t": "req", "id": 1, "op": "account.qwen_console_report",
                    "args": {"account_id": id.to_string(), "report": report},
                }),
                "res",
            ),
        ] {
            let mut body = vec![frames::TEXT];
            serde_json::to_writer(&mut body, &request).ok()?;
            stream
                .write_all(&frames::request_frame(&body).ok()?)
                .await
                .ok()?;
            let frame = frames::read_frame(&mut stream).await.ok()??;
            let [frames::TEXT, payload @ ..] = frame.as_slice() else {
                return None;
            };
            let response: Value = serde_json::from_slice(payload).ok()?;
            if response["t"] != reply || (reply == "res" && response["ok"] != true) {
                return None;
            }
        }
        Some(())
    };
    matches!(
        time::timeout(Duration::from_secs(3), exchange).await,
        Ok(Some(()))
    )
}
