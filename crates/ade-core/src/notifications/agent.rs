//! Only the launched CLI's hook reports enter this generation's state. The
//! hook records one byte, so prompts, assistant messages and vendor errors
//! never enter the notification pipeline.

use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_platform::{LaunchSpec, quote_hook_argument};
use serde_json::{Value, json};

use super::{Episode, Message, Signal};
use crate::{lan::records, store::TerminalRecord, supervisor::Service};

const QUIET_AFTER: Duration = Duration::from_secs(300);
const MAX_REPORT_BYTES: u64 = 65_536;
const MAX_SIGNALS: u64 = 65_536;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Client {
    Claude,
    Codex,
}

impl Client {
    fn from_program(program: &Path) -> Option<Self> {
        let name = program.file_name()?.to_str()?.to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }
}

pub(crate) struct Agent {
    project_id: String,
    project_name: String,
    name: String,
    terminal: String,
    signal_file: Option<SignalFile>,
    activity: Mutex<Activity>,
}

struct SignalFile {
    path: PathBuf,
    file: File,
    settings: Option<PathBuf>,
}

impl Drop for SignalFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(settings) = &self.settings {
            let _ = std::fs::remove_file(settings);
        }
    }
}

struct Activity {
    episode: Episode,
    head: u64,
    since: Instant,
    offset: u64,
    // Input may arrive concurrently with the watcher. Order it after the
    // hook events already written and before subsequent events.
    input_at: Option<u64>,
}

impl Agent {
    pub(crate) fn launch(
        service: &Service,
        row: &TerminalRecord,
        project_name: String,
        spec: &mut LaunchSpec,
        head: u64,
    ) -> Option<Self> {
        let client = Client::from_program(Path::new(&spec.program))?;
        let project_id = row.project_id.clone()?;
        let name = row.title_user.as_deref().unwrap_or(client.name()).into();
        let terminal = row.id.clone();
        let signal_file = install_hook(service, spec, client);
        if signal_file.is_none() {
            service.trace("notifications.hook_unavailable");
        }
        Some(Self {
            project_id,
            project_name,
            name,
            terminal,
            signal_file,
            activity: Mutex::new(Activity {
                episode: Episode::default(),
                head,
                since: Instant::now(),
                offset: 0,
                input_at: None,
            }),
        })
    }

    pub(crate) fn input(&self) {
        let mut activity = self.activity.lock().expect("agent activity poisoned");
        let written = self
            .signal_file
            .as_ref()
            .and_then(|report| report.file.metadata().ok())
            .map_or(0, |meta| meta.len());
        activity.input_at = Some(written.min(MAX_SIGNALS));
        activity.since = Instant::now();
    }

    pub(crate) fn observe(&self, service: &Arc<Service>, head: u64, time: Instant) {
        let mut activity = self.activity.lock().expect("agent activity poisoned");
        if head != activity.head {
            activity.head = head;
            activity.since = time;
            activity.episode.record(Signal::Output);
        }
        let mut bytes = [0_u8; 256];
        let read = self
            .signal_file
            .as_ref()
            .map_or(0, |report| (&report.file).read(&mut bytes).unwrap_or(0));
        for byte in &bytes[..read] {
            clear_on_input(&mut activity);
            activity.offset += 1;
            if let Some(signal) = decode(*byte) {
                if matches!(signal, Signal::Active) {
                    activity.since = time;
                }
                self.record(service, &mut activity.episode, signal);
            }
        }
        clear_on_input(&mut activity);
        if time.saturating_duration_since(activity.since) >= QUIET_AFTER {
            self.record(service, &mut activity.episode, Signal::Quiet);
        }
    }

    fn record(&self, service: &Arc<Service>, episode: &mut Episode, signal: Signal) {
        if let Some(reason) = episode.record(signal) {
            service.notifications.dispatch(
                service,
                reason,
                Message {
                    project: self.project_name.clone(),
                    agent: self.name.clone(),
                    link: service
                        .remote
                        .terminal_link(&self.terminal, &self.project_id),
                },
            );
        }
    }
}

fn clear_on_input(activity: &mut Activity) {
    if activity
        .input_at
        .is_some_and(|offset| activity.offset >= offset)
    {
        activity.input_at = None;
        activity.episode.record(Signal::Active);
    }
}

fn install_hook(service: &Service, spec: &mut LaunchSpec, client: Client) -> Option<SignalFile> {
    let executable = std::env::current_exe().ok()?;
    let dir = service.platform.paths.dirs().runtime.join("agent-signals");
    service.platform.paths.ensure_private_dir(&dir).ok()?;
    let path = dir.join(uuid::Uuid::now_v7().to_string());
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .ok()?;
    let mut report = SignalFile {
        path,
        file,
        settings: None,
    };
    service
        .platform
        .paths
        .ensure_private_file(&report.file)
        .ok()?;
    let executable = executable.to_str()?;
    let path = report.path.to_str()?;
    match client {
        Client::Claude => {
            // Claude already accepts a launch-specific settings file. Keep
            // an explicit caller-provided override and use the timer there.
            if spec
                .args
                .iter()
                .any(|arg| arg == "--settings" || arg.to_string_lossy().starts_with("--settings="))
            {
                return None;
            }
            let events = [
                "UserPromptSubmit",
                "PostToolUse",
                "PermissionRequest",
                "Stop",
                "StopFailure",
                "Notification",
            ];
            let hooks = events
                .into_iter()
                .map(|event| {
                    let command = format!(
                        "{} --ade-notify-hook claude {} {event}",
                        quote_hook_argument(executable),
                        quote_hook_argument(path)
                    );
                    (
                        event.to_owned(),
                        json!([{ "hooks": [{ "type": "command", "command": command }] }]),
                    )
                })
                .collect::<serde_json::Map<_, _>>();
            let settings = report.path.with_extension("json");
            records::save_json(
                service.platform.paths.as_ref(),
                &settings,
                &json!({ "hooks": hooks }),
            )
            .ok()?;
            spec.args
                .extend(["--settings".into(), settings.as_os_str().into()]);
            report.settings = Some(settings);
        }
        Client::Codex => {
            if spec.args.iter().any(|arg| {
                let arg = arg.to_string_lossy();
                arg.starts_with("notify=") || arg.starts_with("--config=notify=")
            }) {
                return None;
            }
            let mut command: Vec<_> = [executable, "--ade-notify-hook", "codex", path]
                .into_iter()
                .map(str::to_owned)
                .collect();
            if let Some(original) = codex_notify(spec, service.platform.paths.home()) {
                command.extend(original);
            }
            let quoted_array =
                toml::Value::Array(command.into_iter().map(toml::Value::String).collect());
            spec.args
                .splice(0..0, ["-c".into(), format!("notify={quoted_array}").into()]);
        }
    }
    Some(report)
}

fn codex_notify(spec: &LaunchSpec, home: &Path) -> Option<Vec<String>> {
    #[derive(serde::Deserialize)]
    struct Config {
        notify: Option<Vec<String>>,
    }
    let config_dir = spec
        .env
        .get(OsStr::new("CODEX_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let source = std::fs::read_to_string(spec.cwd.join(config_dir).join("config.toml")).ok()?;
    toml::from_str::<Config>(&source).ok()?.notify
}

fn encode(signal: Signal) -> u8 {
    match signal {
        Signal::Active => b'A',
        Signal::Ready => b'R',
        Signal::Approval => b'P',
        Signal::Limit => b'L',
        Signal::Output | Signal::Quiet => unreachable!(),
    }
}

fn decode(byte: u8) -> Option<Signal> {
    match byte {
        b'A' => Some(Signal::Active),
        b'R' => Some(Signal::Ready),
        b'P' => Some(Signal::Approval),
        b'L' => Some(Signal::Limit),
        _ => None,
    }
}

fn classify(client: &str, event: &str, body: &Value) -> Option<Signal> {
    match (client, event) {
        ("claude", "UserPromptSubmit" | "PostToolUse") => Some(Signal::Active),
        ("claude", "PermissionRequest") => Some(Signal::Approval),
        ("claude", "Stop") => Some(Signal::Ready),
        ("claude", "StopFailure") if body["error"] == "rate_limit" => Some(Signal::Limit),
        ("claude", "Notification") => match body["notification_type"].as_str()? {
            "permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog" => {
                Some(Signal::Approval)
            }
            "idle_prompt" => Some(Signal::Ready),
            "quota_auto_resume_stale" | "quota_auto_resume_disabled" => Some(Signal::Limit),
            "quota_auto_resume_fired" => Some(Signal::Active),
            _ => None,
        },
        ("codex", "") if body["type"] == "agent-turn-complete" => Some(Signal::Ready),
        _ => None,
    }
}

/// The CLI executes this mode without starting a second core. Always return
/// silently, even if the original generation has already exited.
pub fn hook_main(mut args: impl Iterator<Item = OsString>) {
    let (Some(client), Some(path)) = (args.next(), args.next()) else {
        return;
    };
    let Some(client) = client.to_str() else {
        return;
    };
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || path
            .parent()
            .and_then(Path::file_name)
            .is_none_or(|dir| dir != "agent-signals")
        || path
            .file_name()
            .and_then(OsStr::to_str)
            .is_none_or(|name| uuid::Uuid::parse_str(name).is_err())
    {
        return;
    }
    let mut tail: Vec<_> = args.collect();
    let Some(payload) = tail.pop() else { return };
    let (event, body): (&str, Value) = match client {
        "claude" => {
            let Some(event) = payload.to_str() else {
                return;
            };
            let mut json = Vec::new();
            if std::io::stdin()
                .take(MAX_REPORT_BYTES + 1)
                .read_to_end(&mut json)
                .is_err()
                || json.len() as u64 > MAX_REPORT_BYTES
            {
                return;
            }
            let Ok(body) = serde_json::from_slice(&json) else {
                return;
            };
            (event, body)
        }
        "codex" => {
            let Some(json) = payload
                .to_str()
                .filter(|payload| payload.len() as u64 <= MAX_REPORT_BYTES)
            else {
                return;
            };
            let Ok(body) = serde_json::from_str(json) else {
                return;
            };
            ("", body)
        }
        _ => return,
    };
    if let Some(signal) = classify(client, event, &body)
        && let Ok(mut file) = OpenOptions::new().append(true).open(path)
        && file.metadata().is_ok_and(|meta| meta.len() < MAX_SIGNALS)
    {
        let _ = file.write_all(&[encode(signal)]);
    }
    if client == "codex"
        && let Some((program, args)) = tail.split_first()
    {
        let _ = std::process::Command::new(program)
            .args(args)
            .arg(payload)
            .status();
    }
}
