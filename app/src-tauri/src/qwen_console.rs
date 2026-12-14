//! The desktop owns each Qwen console and samples it independently of the Limits page.

mod navigation;
mod placement;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Manager, Url, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window,
    utils::config::BackgroundThrottlingPolicy,
    webview::{NewWindowResponse, PageLoadEvent},
};
use tokio::{fs, io::AsyncWriteExt, sync::Notify, time};
use uuid::Uuid;

use self::{
    navigation::{Page, SignIn, home},
    placement::{ConsoleWindow, Placement},
};
use crate::{Bridge, frames};

const LABEL: &str = "qwen-console-";
const PAGE_PROBE: &str = include_str!("qwen_console.js");
const TICK: Duration = Duration::from_secs(20);
const HOUR: Duration = Duration::from_secs(3600);
const FAILURE_BACKOFF: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    HOUR,
];
// Allow a 3.5-second import and up to three 3.5-second requests, plus polling.
const PROBE_TIMEOUT: Duration = Duration::from_secs(16);

#[derive(Default)]
pub struct Consoles {
    wake: Arc<Notify>,
    opening: tokio::sync::Mutex<()>,
    retry_all: AtomicBool,
    retry_accounts: Mutex<HashSet<Uuid>>,
    sessions: Mutex<HashMap<Uuid, Arc<Session>>>,
}

impl Consoles {
    fn retry(&self, id: Uuid) {
        self.retry_accounts
            .lock()
            .expect("Qwen retries poisoned")
            .insert(id);
        self.wake.notify_one();
    }

    fn session(&self, id: Uuid) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .expect("Qwen sessions poisoned")
            .get(&id)
            .cloned()
    }
}

#[derive(Default)]
struct Session {
    sign_in: Mutex<SignIn>,
    placement: Mutex<Option<Placement>>,
}

impl Session {
    fn page(&self, url: &Url) -> Page {
        self.sign_in
            .lock()
            .expect("Qwen sign-in poisoned")
            .page(url, Instant::now())
    }

    fn begin_sign_in(&self) {
        self.sign_in
            .lock()
            .expect("Qwen sign-in poisoned")
            .begin(Instant::now());
    }

    fn placement(&self) -> Option<Placement> {
        *self.placement.lock().expect("Qwen placement poisoned")
    }

    fn set_placement(&self, value: Option<Placement>) {
        *self.placement.lock().expect("Qwen placement poisoned") = value;
    }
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
    session: Weak<Session>,
    last_probe: Option<Instant>,
    last_report: Option<Report>,
    failed_probes: usize,
    sent: Option<(Report, Instant)>,
    login_page: bool,
}

impl Slot {
    fn due(&self, now: Instant, retry: bool) -> bool {
        let healthy = matches!(self.last_report, Some(Report::Month { .. }));
        let interval = if healthy {
            HOUR
        } else {
            FAILURE_BACKOFF[self.failed_probes.saturating_sub(1)]
        };
        self.login_page
            || (retry && !healthy)
            || self
                .last_probe
                .is_none_or(|at| now.duration_since(at) >= interval)
    }

    fn complete_probe(&mut self, report: Report) -> Report {
        self.failed_probes = if matches!(report, Report::Month { .. }) {
            0
        } else {
            (self.failed_probes + 1).min(FAILURE_BACKOFF.len())
        };
        self.last_report = Some(report.clone());
        report
    }
}

fn account(label: &str) -> Option<Uuid> {
    label.strip_prefix(LABEL)?.parse().ok()
}

fn profile_root(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_local_data_dir().ok()?.join("qwen-console"))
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
    if !live_accounts(&app)
        .await
        .ok_or("window_unavailable")?
        .contains(&id)
    {
        return Err("invalid_account");
    }
    let directory = profile_root(&app)
        .ok_or("window_unavailable")?
        .join(id.to_string());
    if let Some(window) = app.get_webview_window(&label) {
        let session = state.session(id).ok_or("window_unavailable")?;
        if window
            .url()
            .is_ok_and(|url| matches!(session.page(&url), Page::Vendor | Page::Blocked))
        {
            window.navigate(home()).map_err(|_| "window_unavailable")?;
        }
        let console = ConsoleWindow {
            window: &window,
            directory: &directory,
        };
        let placement = session.placement();
        if !console.reveal(placement).await {
            return Err("window_unavailable");
        }
        // An explicit open keeps a signed-in window visible until the next sign-in.
        if placement.is_some() {
            session.set_placement(Some(Placement::Foreground));
        }
        state.retry(id);
        return Ok(());
    }

    let mac_profile = match ade_platform::webview_profile() {
        ade_platform::WebviewProfile::Identifier => true,
        ade_platform::WebviewProfile::Directory => false,
        ade_platform::WebviewProfile::Unsupported => return Err("qwen_requires_macos_14"),
    };
    // The directory also identifies ADE's Qwen profiles when WebKit stores the data elsewhere.
    fs::create_dir_all(&directory)
        .await
        .map_err(|_| "window_unavailable")?;
    let current_app = app.clone();
    let current_label = label.clone();
    let session = Arc::new(Session::default());
    let navigation_session = session.clone();
    let popup_session = session.clone();
    let load_session = session.clone();
    let builder = WebviewWindowBuilder::new(&app, label, WebviewUrl::External(home()))
        .title(title)
        .inner_size(1060.0, 760.0)
        .skip_taskbar(true)
        .on_navigation(move |url| match url.host_str() {
            Some("accounts.google.com") => false,
            Some("github.com") => navigation_session.page(url) == Page::Github,
            // WebKit also calls this for frames, including CAPTCHA and sign-in.
            _ => true,
        })
        .on_new_window(move |url, _| {
            if matches!(popup_session.page(&url), Page::AlibabaLogin | Page::Github) {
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
        .on_page_load(move |window, event| {
            if !window.url().is_ok_and(|url| url == *event.url()) {
                return;
            }
            let now = Instant::now();
            let mut sign_in = load_session.sign_in.lock().expect("Qwen sign-in poisoned");
            let page = sign_in.page(event.url(), now);
            let finished = event.event() == PageLoadEvent::Finished;
            let return_home =
                page == Page::Blocked || (finished && sign_in.completed_load(&page, now));
            drop(sign_in);
            if return_home {
                let _ = window.navigate(home());
            } else if finished {
                window.state::<Consoles>().retry(id);
            }
        });

    let builder = if mac_profile {
        builder
            .profile_identifier(*id.as_bytes())
            .background_throttling(BackgroundThrottlingPolicy::Disabled)
    } else {
        builder.data_directory(directory)
    };

    builder.build().map_err(|_| "window_unavailable")?;
    state
        .sessions
        .lock()
        .expect("Qwen sessions poisoned")
        .insert(id, session);
    state.retry(id);
    Ok(())
}

#[tauri::command]
pub fn refresh_qwen_consoles(webview: Webview, state: tauri::State<'_, Consoles>) {
    if main_view(&webview).is_ok() {
        state.retry_all.store(true, Ordering::Release);
        state.wake.notify_one();
    }
}

pub fn window_destroyed(window: &Window) {
    if let Some(id) = account(window.label()) {
        let state = window.state::<Consoles>();
        state
            .sessions
            .lock()
            .expect("Qwen sessions poisoned")
            .remove(&id);
        state.wake.notify_one();
    } else if window.label() == "main" {
        for (label, console) in window.app_handle().webview_windows() {
            if account(&label).is_some() {
                let _ = console.close();
            }
        }
    }
}

async fn live_accounts(app: &AppHandle) -> Option<HashSet<Uuid>> {
    let result = request(app, "account.list", json!({"client": "qwen_code"})).await?;
    result["accounts"]
        .as_array()?
        .iter()
        .map(|account| account["id"].as_str()?.parse().ok())
        .collect()
}

async fn reconcile_profiles(app: &AppHandle) -> Option<HashSet<Uuid>> {
    let Ok(mut entries) = fs::read_dir(profile_root(app)?).await else {
        return Some(HashSet::new());
    };
    let mut profiles = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        if let Some(id) = name.to_str().and_then(|name| name.parse::<Uuid>().ok())
            && name == id.to_string().as_str()
            && entry.file_type().await.is_ok_and(|kind| kind.is_dir())
        {
            profiles.push((id, entry.path()));
        }
    }
    if profiles.is_empty() {
        return Some(HashSet::new());
    }
    let live = live_accounts(app).await?;
    let mut removed = HashSet::new();
    for (id, directory) in profiles {
        if live.contains(&id) {
            continue;
        }
        removed.insert(id);
        if let Some(window) = app.get_webview_window(&format!("{LABEL}{id}")) {
            let _ = window.destroy();
            // Drop the WebView before deleting its data. An in-use profile is retried.
            continue;
        }
        let removable = match ade_platform::webview_profile() {
            ade_platform::WebviewProfile::Directory => true,
            ade_platform::WebviewProfile::Identifier => remove_identifier(app, id).await,
            ade_platform::WebviewProfile::Unsupported => false,
        };
        if removable {
            let _ = fs::remove_dir_all(directory).await;
        }
    }
    Some(removed)
}

async fn remove_identifier(app: &AppHandle, id: Uuid) -> bool {
    time::timeout(Duration::from_secs(3), async {
        ade_platform::remove_wkwebview_profile!(app, *id.as_bytes())
    })
    .await
    .unwrap_or(false)
}

pub fn start(app: &AppHandle) {
    let app = app.clone();
    let wake = app.state::<Consoles>().wake.clone();
    tauri::async_runtime::spawn(async move {
        let mut slots: HashMap<Uuid, Slot> = HashMap::new();
        let mut removed = HashSet::new();
        let mut last_profile_check: Option<Instant> = None;
        loop {
            let _ = time::timeout(TICK, wake.notified()).await;
            let state = app.state::<Consoles>();
            if last_profile_check.is_none_or(|at| at.elapsed() >= TICK)
                && let Ok(_opening) = state.opening.try_lock()
            {
                last_profile_check = Some(Instant::now());
                if let Some(ids) = reconcile_profiles(&app).await {
                    slots.retain(|id, _| !ids.contains(id));
                    removed = ids;
                }
            }
            let retry_all = state.retry_all.swap(false, Ordering::AcqRel);
            let retry_accounts =
                std::mem::take(&mut *state.retry_accounts.lock().expect("Qwen retries poisoned"));
            let windows: HashMap<_, _> = app
                .webview_windows()
                .into_iter()
                .filter_map(|(label, window)| {
                    let id = account(&label)?;
                    (!removed.contains(&id)).then_some((id, window))
                })
                .collect();
            for &id in windows.keys() {
                slots.entry(id).or_default();
            }
            for (&id, slot) in &mut slots {
                let report = match windows.get(&id) {
                    Some(window) => match state.session(id) {
                        Some(session) => {
                            if slot.session.as_ptr() != Arc::as_ptr(&session) {
                                *slot = Slot {
                                    session: Arc::downgrade(&session),
                                    sent: slot.sent.take(),
                                    ..Slot::default()
                                };
                            }
                            let report = sample(
                                window,
                                &session,
                                slot,
                                retry_all || retry_accounts.contains(&id),
                            )
                            .await;
                            update_placement(&app, &state, id, window, &session, &report).await;
                            report
                        }
                        None => Report::Closed,
                    },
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

async fn update_placement(
    app: &AppHandle,
    state: &Consoles,
    id: Uuid,
    window: &WebviewWindow,
    session: &Arc<Session>,
    report: &Report,
) {
    if !matches!(report, Report::Month { .. } | Report::SignIn) {
        return;
    }
    let _opening = state.opening.lock().await;
    if !state
        .session(id)
        .is_some_and(|current| Arc::ptr_eq(&current, session))
    {
        return;
    }
    let Some(root) = profile_root(app) else {
        return;
    };
    let directory = root.join(id.to_string());
    let console = ConsoleWindow {
        window,
        directory: &directory,
    };
    let placement = session.placement();
    match (report, placement) {
        (Report::Month { .. }, None) => session.set_placement(Some(console.park().await)),
        (Report::SignIn, Some(Placement::Foreground)) => session.set_placement(None),
        (Report::SignIn, Some(_)) if console.reveal(placement).await => session.set_placement(None),
        _ => {}
    }
}

pub(crate) async fn evaluate<T: DeserializeOwned>(
    window: &WebviewWindow,
    script: String,
) -> Option<T> {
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

async fn sample(window: &WebviewWindow, session: &Session, slot: &mut Slot, retry: bool) -> Report {
    match window.url().ok().map(|url| session.page(&url)) {
        Some(Page::AlibabaLogin | Page::Github) => {
            slot.login_page = true;
            slot.last_report = None;
            return Report::SignIn;
        }
        Some(Page::Blocked) => {
            let _ = window.navigate(home());
            return Report::Loading;
        }
        Some(Page::Vendor) => return Report::Unavailable,
        Some(Page::Console) => {}
        None => return Report::Loading,
    }
    let due = slot.due(Instant::now(), retry);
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
                None => return slot.complete_probe(Report::Unavailable),
            }
            let result = time::timeout(PROBE_TIMEOUT, result(window))
                .await
                .ok()
                .flatten();
            let report = match result {
                Some(PageResult::SignIn) => {
                    session.begin_sign_in();
                    slot.login_page = true;
                    Report::SignIn
                }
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
            slot.complete_probe(report)
        }
        Some("sign_in") => {
            session.begin_sign_in();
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
        Some(_) => {
            slot.last_report = Some(Report::Unavailable);
            Report::Unavailable
        }
    }
}

async fn result(window: &WebviewWindow) -> Option<PageResult> {
    loop {
        let value = evaluate::<Option<PageResult>>(
            window,
            concat!(
                "location.origin === 'https://modelstudio.console.alibabacloud.com' && ",
                "/^\\/ap-southeast-1\\/subscription\\/token-plan(?:\\/|$)/.test(location.pathname) ",
                "? globalThis.__adeQwenRead?.result ?? null : null"
            )
            .into(),
        )
        .await?;
        if value.is_some() {
            return value;
        }
        time::sleep(Duration::from_millis(200)).await;
    }
}

async fn send(app: &AppHandle, id: Uuid, report: &Report) -> bool {
    request(
        app,
        "account.qwen_console_report",
        json!({"account_id": id.to_string(), "report": report}),
    )
    .await
    .is_some()
}

async fn request(app: &AppHandle, operation: &str, args: Value) -> Option<Value> {
    let platform = app.state::<Bridge>().platform().ok()?;
    let exchange = async {
        let mut stream = platform
            .ipc
            .connect(Duration::from_secs(2))
            .await
            .ok()?
            .stream;
        let mut response = Value::Null;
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
                    "t": "req", "id": 1, "op": operation, "args": args,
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
            response = serde_json::from_slice(payload).ok()?;
            if response["t"] != reply || (reply == "res" && response["ok"] != true) {
                return None;
            }
        }
        response.get_mut("result").map(Value::take)
    };
    time::timeout(Duration::from_secs(3), exchange).await.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_probes_back_off_and_manual_retries_bypass_the_delay() {
        let mut started = Instant::now();
        let mut slot = Slot::default();
        for (report, minutes) in [
            (Report::SignIn, 1),
            (Report::Unavailable, 5),
            (Report::Unavailable, 15),
            (Report::Unavailable, 60),
            (Report::Unavailable, 60),
        ] {
            slot.last_probe = Some(started);
            slot.complete_probe(report);
            let next = started + Duration::from_secs(minutes * 60);
            assert!(slot.due(started, true));
            assert!(!slot.due(next - Duration::from_millis(1), false));
            assert!(slot.due(next, false));
            started = next;
        }
        slot.last_probe = Some(started);
        slot.complete_probe(Report::Month {
            used_percent: 42.,
            resets_at_ms: 2,
            read_at_ms: 1,
        });
        assert!(!slot.due(started + Duration::from_secs(60), true));
        assert!(slot.due(started + HOUR, false));
        slot.last_probe = Some(started + HOUR);
        slot.complete_probe(Report::Unavailable);
        assert!(slot.due(started + HOUR + Duration::from_secs(60), false));
    }
}
