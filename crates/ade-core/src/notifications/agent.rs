//! ADE-44 notification episodes consume reports admitted for the live generation.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_platform::{LaunchSpec, quote_hook_argument};
use serde_json::json;

use super::{Episode, Message, Signal};
use crate::{
    lan::records,
    store::TerminalRecord,
    supervisor::Service,
    wire::agents::{AccountClient, AdapterReportSource, ReportArgs},
};

const QUIET_AFTER: Duration = Duration::from_secs(300);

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

    fn account_client(self) -> AccountClient {
        match self {
            Self::Claude => AccountClient::ClaudeCode,
            Self::Codex => AccountClient::Codex,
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
    client: AccountClient,
    hook: Option<InstalledHook>,
    activity: Mutex<Activity>,
}

struct InstalledHook {
    settings: Option<PathBuf>,
}

impl Drop for InstalledHook {
    fn drop(&mut self) {
        if let Some(settings) = &self.settings {
            let _ = std::fs::remove_file(settings);
        }
    }
}

struct Activity {
    episode: Episode,
    head: u64,
    since: Instant,
}

impl Activity {
    fn observe_output(&mut self, head: u64, time: Instant) {
        if head > self.head {
            self.head = head;
            self.since = time;
            self.episode.record(Signal::Output);
        }
    }
}

impl Agent {
    pub(crate) fn launch(
        service: &Service,
        row: &TerminalRecord,
        project_name: String,
        spec: &mut LaunchSpec,
        head: u64,
        role_tab: bool,
    ) -> Option<Self> {
        let client = Client::from_program(Path::new(&spec.program))?;
        let project_id = row.project_id.clone()?;
        let name = row.title_user.as_deref().unwrap_or(client.name()).into();
        let terminal = row.id.clone();
        let hook = (!role_tab)
            .then(|| install_hook(service, spec, client))
            .flatten();
        if hook.is_none() && !role_tab {
            service.trace("notifications.hook_unavailable");
        }
        Some(Self {
            project_id,
            project_name,
            name,
            terminal,
            client: client.account_client(),
            hook,
            activity: Mutex::new(Activity {
                episode: Episode::default(),
                head,
                since: Instant::now(),
            }),
        })
    }

    pub(crate) fn input(&self) {
        let mut activity = self.activity.lock().expect("agent activity poisoned");
        activity.episode.record(Signal::Active);
        activity.since = Instant::now();
    }

    pub(crate) fn observe(&self, service: &Arc<Service>, head: u64, time: Instant) {
        let mut activity = self.activity.lock().expect("agent activity poisoned");
        activity.observe_output(head, time);
        if time.saturating_duration_since(activity.since) >= QUIET_AFTER {
            self.record(service, &mut activity.episode, Signal::Quiet);
        }
    }

    pub(crate) fn installed_client(&self) -> Option<AccountClient> {
        self.hook.as_ref().map(|_| self.client)
    }

    pub(crate) fn report(&self, service: &Arc<Service>, report: &ReportArgs, head: u64) {
        if report.truncated {
            return;
        }
        if let Some(signal) = classify(report) {
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            let time = Instant::now();
            activity.observe_output(head, time);
            if matches!(signal, Signal::Active) {
                activity.since = time;
            }
            self.record(service, &mut activity.episode, signal);
            service.platform.trace.emit(
                &self.terminal,
                None,
                ade_platform::Stage::Core("notifications.report_consumed"),
            );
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

fn install_hook(service: &Service, spec: &mut LaunchSpec, client: Client) -> Option<InstalledHook> {
    let executable = std::env::current_exe().ok()?;
    let executable = executable.to_str()?;
    let mut hook = InstalledHook { settings: None };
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
                        "{} --ade-hook claude_hook {event}",
                        quote_hook_argument(executable)
                    );
                    (
                        event.to_owned(),
                        json!([{ "hooks": [{ "type": "command", "command": command }] }]),
                    )
                })
                .collect::<serde_json::Map<_, _>>();
            let dir = service.platform.paths.dirs().runtime.join("agent-hooks");
            service.platform.paths.ensure_private_dir(&dir).ok()?;
            let settings = dir.join(format!("{}.json", uuid::Uuid::now_v7()));
            records::save_json(
                service.platform.paths.as_ref(),
                &settings,
                &json!({ "hooks": hooks }),
            )
            .ok()?;
            spec.args
                .extend(["--settings".into(), settings.as_os_str().into()]);
            hook.settings = Some(settings);
        }
        Client::Codex => {
            if spec.args.iter().any(|arg| {
                let arg = arg.to_string_lossy();
                arg.starts_with("notify=") || arg.starts_with("--config=notify=")
            }) {
                return None;
            }
            let mut command: Vec<_> = [executable, "--ade-hook", "codex_notify"]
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
    #[cfg(feature = "test-loopback")]
    if let Some((root, suffix)) = service.hook_test_instance.get() {
        spec.env.set(crate::agents::TEST_HOOK_ROOT, root);
        spec.env.set(crate::agents::TEST_HOOK_INSTANCE, suffix);
    }
    Some(hook)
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

fn classify(report: &ReportArgs) -> Option<Signal> {
    use AdapterReportSource::{ClaudeHook, CodexNotify};
    let body = &report.payload;
    match (report.source, report.event.as_deref()) {
        (ClaudeHook, Some("UserPromptSubmit" | "PostToolUse")) => Some(Signal::Active),
        (ClaudeHook, Some("PermissionRequest")) => Some(Signal::Approval),
        (ClaudeHook, Some("Stop")) => Some(Signal::Ready),
        (ClaudeHook, Some("StopFailure")) if body.get("error")? == "rate_limit" => {
            Some(Signal::Limit)
        }
        (ClaudeHook, Some("Notification")) => match body.get("notification_type")?.as_str()? {
            "permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog" => {
                Some(Signal::Approval)
            }
            "idle_prompt" => Some(Signal::Ready),
            "quota_auto_resume_stale" | "quota_auto_resume_disabled" => Some(Signal::Limit),
            "quota_auto_resume_fired" => Some(Signal::Active),
            _ => None,
        },
        (CodexNotify, None) if body.get("type")? == "agent-turn-complete" => Some(Signal::Ready),
        _ => None,
    }
}
