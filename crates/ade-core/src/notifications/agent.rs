//! What an agent's live generation tells the owner. A role's tab follows the one rule of what
//! waits (docs/contracts/waiting.md) and says when the person's own turn is over; a tab without a
//! role has only its client's reports, in ADE-44 notification episodes.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ade_platform::{HostOs, LaunchSpec, hook_entry, host_os};
use serde_json::json;

use super::{Episode, Message, Signal, Stopped, Typed, turns::Turns};
use crate::{
    agents::{
        client_began,
        managed::QUESTION_TOOL,
        prompt_text,
        waits::{self, Asked, Tab},
    },
    claude::Generation,
    lan::records,
    store::{Store, TerminalRecord},
    supervisor::{Service, now, timestamp},
    tasks::{
        ended::AfterStop,
        mail::{self, UnreadRecipient},
    },
    wire::{
        agents::{AccountClient, AdapterReportSource, AdapterState, ReportArgs},
        control::ControlSet,
        terminals::{RestartObstacle, State, WaitReason, Waits},
    },
};

const QUIET_AFTER: Duration = Duration::from_secs(300);
/// How often a role's tab is asked what it waits for.
const LOOK_EVERY: Duration = Duration::from_secs(1);

pub(crate) fn client_name(client: AccountClient) -> &'static str {
    match client {
        AccountClient::ClaudeCode => "Claude Code",
        AccountClient::Codex => "Codex",
        AccountClient::QwenCode => "Qwen Code",
        AccountClient::Antigravity => "Antigravity",
        AccountClient::OpenCode2 => "OpenCode 2",
    }
}

pub(crate) struct Agent {
    project_id: String,
    project_name: String,
    name: String,
    terminal: String,
    generation: u64,
    client: AccountClient,
    role: bool,
    hook: Option<InstalledHook>,
    /// The core holds the permission requests of a managed dialogue and announces each itself.
    dialogue: bool,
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

/// The id and the reason of a wait, and why the agent did not go on.
type Shown = (
    String,
    WaitReason,
    (
        Option<RestartObstacle>,
        Option<crate::wire::accounts::PaidElsewhere>,
    ),
);

struct Activity {
    episode: Episode,
    head: u64,
    since: Instant,
    turns: Turns,
    /// The person typed after the last permission request.
    answered: bool,
    asked_again_at: Option<i64>,
    /// The open request of a raw terminal is Claude Code's question tool.
    question: bool,
    /// The waits already told: one can go and come back, as a limit does while its tab is read.
    told: BTreeSet<String>,
    /// The wait the tab was last published with.
    shown: Option<Shown>,
    next_look: Instant,
    /// OpenCode sends no reports: its last turn's start and end, as the state shows them.
    seen_turn: (Option<i64>, Option<i64>),
}

impl Activity {
    fn new(head: u64, time: Instant) -> Self {
        Self {
            episode: Episode::default(),
            head,
            since: time,
            turns: Turns::default(),
            answered: false,
            asked_again_at: None,
            question: false,
            told: BTreeSet::new(),
            shown: None,
            next_look: time,
            seen_turn: (None, None),
        }
    }

    fn observe_output(&mut self, head: u64, time: Instant) {
        if head > self.head {
            self.head = head;
            self.since = time;
            self.episode.record(Signal::Output);
        }
    }

    /// For how long the terminal has shown nothing and taken no input, before its first turn.
    fn silent(&self, time: Instant) -> Option<i64> {
        (!self.turns.begun()).then(|| {
            let quiet = time.saturating_duration_since(self.since);
            i64::try_from(quiet.as_millis()).unwrap_or(i64::MAX)
        })
    }
}

impl Agent {
    pub(crate) fn launch(
        service: &Service,
        row: &TerminalRecord,
        project_name: String,
        spec: &mut LaunchSpec,
        head: u64,
        (role_tab, dialogue): (bool, bool),
        legacy_title: Option<String>,
    ) -> Option<Self> {
        let client = AccountClient::from_program(Path::new(&spec.program)).filter(|client| {
            role_tab || matches!(client, AccountClient::ClaudeCode | AccountClient::Codex)
        })?;
        let project_id = row.project_id.clone()?;
        let name = legacy_title
            .or_else(|| row.title_user.clone())
            .unwrap_or_else(|| client_name(client).to_owned());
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
            generation: row.generation,
            client,
            role: role_tab,
            hook,
            dialogue,
            activity: Mutex::new(Activity::new(head, Instant::now())),
        })
    }

    /// Whether ADE put its hooks into this launch.
    pub(crate) fn has_hook(&self) -> bool {
        self.hook.is_some()
    }

    pub(crate) fn input(&self) {
        let mut activity = self.activity.lock().expect("agent activity poisoned");
        activity.episode.record(Signal::Active);
        activity.since = Instant::now();
        activity.answered = true;
    }

    /// What the raw terminal itself shows.
    pub(crate) fn asked_in_terminal(&self) -> Asked {
        let activity = self.activity.lock().expect("agent activity poisoned");
        Asked {
            request: None,
            question: activity.question,
            again_at: activity.asked_again_at,
            silent: activity.silent(Instant::now()),
            ..Asked::default()
        }
    }

    /// The caller holds the tab's lifecycle lock and not the store's.
    pub(crate) fn observe(&self, service: &Arc<Service>, head: u64, time: Instant) {
        let mut activity = self.activity.lock().expect("agent activity poisoned");
        activity.observe_output(head, time);
        if self.role {
            drop(activity);
            return self.look(service, time);
        }
        if time.saturating_duration_since(activity.since) >= QUIET_AFTER {
            self.record(service, &mut activity.episode, Signal::Quiet);
        }
    }

    /// Tell the owner why the core stopped this agent, whether it goes on by itself, and from when
    /// (accounts.md 4.4).
    pub(crate) fn gate_stopped(
        &self,
        service: &Arc<Service>,
        why: &Stopped<'_>,
        after: &AfterStop,
    ) {
        service.platform.trace.emit(
            &self.terminal,
            None,
            ade_platform::Stage::Core("notifications.gate_stop"),
        );
        service.notifications.agent_stopped(
            service,
            (&self.project_name, &self.name),
            (&self.terminal, &self.project_id),
            why,
            after,
        );
    }

    /// A new permission request waits in the role's managed dialogue (adapters.md 13.6).
    pub(crate) fn permission_asked(&self, service: &Arc<Service>) {
        let asked = service.pty.asked(&self.terminal, self.generation);
        let at = now();
        let wait = Waits {
            id: waits::permission_id(self.generation, &asked, at),
            reason: asked.reason(),
            since: timestamp(at),
            obstacle: None,
            paid_elsewhere: None,
            by_room: false,
        };
        self.tell(service, &wait);
    }

    fn tell(&self, service: &Arc<Service>, wait: &Waits) {
        let new = {
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            activity.told.insert(wait.id.clone())
        };
        if !new {
            return;
        }
        let who = (self.project_name.as_str(), self.name.as_str());
        if wait.reason == WaitReason::PayerChanged {
            if wait.paid_elsewhere.is_none() {
                // A silent client is told of once for its account (`Manager::tells_of_silence`).
                return;
            }
            let tab = (self.terminal.as_str(), self.project_id.as_str());
            return service.notifications.payer_changed(service, who, tab);
        }
        if wait.reason == WaitReason::KeySignIn {
            return service.notifications.key_sign_in(
                service,
                &self.terminal,
                self.generation,
                &wait.id,
            );
        }
        service
            .notifications
            .wait_began(service, wait, who, &self.terminal);
    }

    fn adapter(&self, store: &Store) -> Option<Generation> {
        store
            .claude_generation(&self.terminal, self.generation)
            .ok()
            .flatten()
    }

    fn look(&self, service: &Arc<Service>, time: Instant) {
        {
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            if time < activity.next_look {
                return;
            }
            activity.next_look = time + LOOK_EVERY;
        }
        let Some(shared) = service.store_handle() else {
            return;
        };
        let asked = service.pty.asked(&self.terminal, self.generation);
        let (adapter, wait, key_wait, wait_looked, shown, silent) = {
            let mut store = shared.lock().expect("store poisoned");
            let Some(adapter) = self.adapter(&store) else {
                return;
            };
            let tab = Tab {
                id: &self.terminal,
                project: Some(&self.project_id),
                state: State::Running,
                generation: self.generation,
                binding: &adapter.binding,
                prompted: adapter.prompt_passed(),
                asked,
            };
            let at = now();
            let Ok(reading) = waits::read_with_mail(&store, &tab, at, Some(&adapter)) else {
                return;
            };
            let key_wait = reading
                .as_ref()
                .is_none_or(|reading| reading.wait.reason != WaitReason::KeySignIn)
                .then(|| crate::pty::key_sign_in::wait(&store, &adapter))
                .flatten();
            let looked =
                service
                    .pty
                    .look_for_wait(service, &mut store, &self.terminal, &adapter, at);
            let (shown, silent) =
                if let Some(reading) = &reading
                    && reading.wait.reason == WaitReason::Unread
                {
                    // Only a person ends it where the payer keeps the letters from the agent.
                    let recipient = match &reading.wait.paid_elsewhere {
                        Some(_) => Ok(UnreadRecipient::Owner),
                        None => mail::unread_recipient(&store, &adapter, &reading.queued, at),
                    };
                    if let Ok(recipient) = recipient {
                        let shown = matches!(recipient, UnreadRecipient::Owner);
                        // Its notice has a time of its own.
                        let tells = service.pty.tells_unread(
                            service,
                            &mut store,
                            (&self.terminal, &adapter),
                            reading,
                            recipient,
                            at,
                        );
                        (shown, !tells)
                    } else {
                        (false, true)
                    }
                } else if let Some(reading) = &reading
                    && reading.wait.id.starts_with(waits::UNDATED_LIMIT_WAIT)
                {
                    // The account handoff covers other undated waits. Claim the ordinary notice
                    // under the same store lock so the handoff never counts this stop twice.
                    let tells = reading.immediate_undated_notice.as_ref().is_some_and(
                        |(account, limit)| {
                            store
                                .claim_immediate_undated_notice(account, &self.terminal, limit, at)
                                .unwrap_or(false)
                        },
                    );
                    (true, !tells)
                } else {
                    (reading.is_some(), false)
                };
            (
                adapter,
                reading.map(|reading| reading.wait),
                key_wait,
                looked,
                shown,
                silent,
            )
        };
        let changed = {
            let id = wait.as_ref().filter(|_| shown).map(|wait| {
                let why = (wait.obstacle, wait.paid_elsewhere.clone());
                (wait.id.clone(), wait.reason, why)
            });
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            activity.shown != id && {
                activity.shown = id;
                true
            }
        };
        if changed || wait_looked {
            service.pty.wait_changed(&self.terminal, self.generation);
        }
        if let Some(wait) = wait.filter(|_| !silent)
            // The core holds these itself and tells each as it comes.
            && !(self.dialogue
                && matches!(wait.reason, WaitReason::Permission | WaitReason::Question))
        {
            self.tell(service, &wait);
        }
        if let Some(wait) = key_wait {
            self.tell(service, &wait);
        }
        if self.client == AccountClient::OpenCode2 {
            self.follow_state(service, &adapter);
        }
    }

    fn typed(&self, service: &Service) -> Typed {
        service
            .pty
            .typed(&self.terminal, self.generation)
            .unwrap_or_default()
    }

    /// A turn's message or its end, as the client's report has it.
    fn follow_turn(&self, service: &Arc<Service>, report: &ReportArgs) {
        use AdapterReportSource::{AntigravityHook, ClaudeHook, CodexNotify, QwenHook};
        let (begins, codex) = match (report.source, report.event.as_deref()) {
            (ClaudeHook | QwenHook, Some("UserPromptSubmit"))
            | (AntigravityHook, Some("PreInvocation")) => (true, false),
            (ClaudeHook | QwenHook | AntigravityHook, Some("Stop")) => (false, false),
            (CodexNotify, None) => (false, true),
            _ => return,
        };
        let Some(shared) = service.store_handle() else {
            return;
        };
        let Some(adapter) = self.adapter(&shared.lock().expect("store poisoned")) else {
            return;
        };
        let briefed = adapter.prompt_passed();
        let typed = self.typed(service);
        let by = {
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            if begins {
                let message = prompt_text(report);
                match message.filter(|_| client_began(report)) {
                    // It came while another turn ran, and that one keeps who began it.
                    Some(_) if !adapter.client_turn() => {}
                    Some(notice) if activity.turns.woke(notice, typed) => {}
                    _ => activity.turns.began(message, briefed, typed, now()),
                }
                return;
            }
            if codex {
                let field = |name: &str| report.payload.get(name);
                let messages = field("input-messages").and_then(serde_json::Value::as_array);
                let started = field("turn-id")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|turn| {
                        crate::agents::codex_binding::completed_turn_started(&adapter, turn)
                    });
                activity.turns.completed(
                    messages
                        .into_iter()
                        .flatten()
                        .filter_map(serde_json::Value::as_str),
                    briefed,
                    typed,
                    started,
                )
            } else if adapter.binding.state == AdapterState::WaitingInput
                && adapter.binding.last_error.is_none()
            {
                activity.turns.ended()
            } else {
                // Antigravity stops also while its background work goes on.
                return;
            }
        };
        // The dialogue knows only the messages that the core sent, not a turn of the client's own.
        let sent = typed.dialogue.filter(|_| !adapter.client_turn());
        self.turn_ended(service, &adapter, sent.or(by));
    }

    fn follow_state(&self, service: &Arc<Service>, adapter: &Generation) {
        let binding = &adapter.binding;
        let typed = self.typed(service);
        let by = {
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            if binding.state == AdapterState::Running {
                activity.seen_turn.0 =
                    crate::wire::accounts::parse_limit_timestamp(&binding.state_since);
            }
            if adapter.last_stop == activity.seen_turn.1 {
                return;
            }
            activity.seen_turn.1 = adapter.last_stop;
            let started = activity.seen_turn.0;
            activity
                .turns
                .completed([], adapter.prompt_passed(), typed, started)
        };
        if binding.state == AdapterState::WaitingInput && binding.last_error.is_none() {
            self.turn_ended(service, adapter, by);
        }
    }

    /// The person talks to a single agent and to the PM of a team, so only these say that the
    /// answer is there. The PM says nothing where nobody knows who started the turn: most of its
    /// turns are other agents' mail.
    fn turn_ended(&self, service: &Arc<Service>, adapter: &Generation, by: Option<bool>) {
        if by == Some(false) {
            return;
        }
        let Some(shared) = service.store_handle() else {
            return;
        };
        let answers = {
            let store = shared.lock().expect("store poisoned");
            let is_pm = || {
                let role = store.role(&adapter.binding.role_id).ok().flatten();
                role.and_then(|role| role.control)
                    .is_some_and(|control| control.set == ControlSet::Pm)
            };
            crate::tasks::is_solo(&store, &self.project_id).unwrap_or(false)
                || by == Some(true) && is_pm()
        };
        if answers {
            service.notifications.turn_ended(
                service,
                (&self.project_name, &self.name),
                (&self.terminal, &self.project_id),
            );
        }
    }

    pub(crate) fn client(&self) -> AccountClient {
        self.client
    }

    pub(crate) fn installed_client(&self) -> Option<AccountClient> {
        self.hook.as_ref().map(|_| self.client)
    }

    pub(crate) fn report(&self, service: &Arc<Service>, report: &ReportArgs, head: u64) {
        if report.truncated {
            return;
        }
        if self.role {
            let event = report.event.as_deref();
            let asks = event == Some("PermissionRequest");
            let mut activity = self.activity.lock().expect("agent activity poisoned");
            // Notifications and the status line come beside an open request and leave it open.
            if report.source == AdapterReportSource::ClaudeHook && event != Some("Notification") {
                let tool = report.payload.get("tool_name");
                activity.question =
                    asks && tool.and_then(serde_json::Value::as_str) == Some(QUESTION_TOOL);
            }
            if asks && std::mem::take(&mut activity.answered) {
                activity.asked_again_at = Some(now());
            }
            drop(activity);
            self.follow_turn(service, report);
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
            service.platform.trace.emit(
                &self.terminal,
                None,
                ade_platform::Stage::Core("notifications.episode_started"),
            );
            if self.role {
                return;
            }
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

/// The `hooks` of the `--settings` file for a Claude Code tab: one entry per event, written as
/// the platform `os` needs it (`ade_platform::hook_entry`).
pub(crate) fn claude_hooks(
    os: HostOs,
    executable: &str,
) -> serde_json::Map<String, serde_json::Value> {
    [
        "UserPromptSubmit",
        "PostToolUse",
        "PermissionRequest",
        "Stop",
        "StopFailure",
        "Notification",
    ]
    .into_iter()
    .map(|event| {
        let hook = hook_entry(os, executable, &["--ade-hook", "claude_hook", event]);
        (event.to_owned(), json!([{ "hooks": [hook] }]))
    })
    .collect()
}

fn install_hook(
    service: &Service,
    spec: &mut LaunchSpec,
    client: AccountClient,
) -> Option<InstalledHook> {
    let executable = ade_platform::own_exe().ok()?;
    let executable = executable.to_str()?;
    let mut hook = InstalledHook { settings: None };
    match client {
        AccountClient::ClaudeCode => {
            // Claude already accepts a launch-specific settings file. Keep
            // an explicit caller-provided override and use the timer there.
            if spec
                .args
                .iter()
                .any(|arg| arg == "--settings" || arg.to_string_lossy().starts_with("--settings="))
            {
                return None;
            }
            let hooks = claude_hooks(host_os(), executable);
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
        AccountClient::Codex => {
            if spec.args.iter().any(|arg| {
                let arg = arg.to_string_lossy();
                arg.starts_with("notify=") || arg.starts_with("--config=notify=")
            }) {
                return None;
            }
            crate::agents::codex::install_notify(spec, service.platform.paths.home(), executable);
        }
        AccountClient::QwenCode | AccountClient::Antigravity | AccountClient::OpenCode2 => {
            return None;
        }
    }
    #[cfg(feature = "test-loopback")]
    crate::agents::set_test_hook_endpoint(service, &mut spec.env);
    Some(hook)
}

fn classify(report: &ReportArgs) -> Option<Signal> {
    use AdapterReportSource::{ClaudeHook, CodexNotify, QwenHook};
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
        (QwenHook, Some("UserPromptSubmit" | "PostToolUse")) => Some(Signal::Active),
        (QwenHook, Some("PermissionRequest")) => Some(Signal::Approval),
        (QwenHook, Some("Stop")) => Some(Signal::Ready),
        (CodexNotify, None) if body.get("type")? == "agent-turn-complete" => Some(Signal::Ready),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_is_silent_from_its_last_output_until_its_first_turn() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut activity = Activity::new(0, start);
        assert_eq!(activity.silent(after(300)), Some(300_000));
        activity.observe_output(10, after(100));
        activity.observe_output(10, after(200));
        assert_eq!(activity.silent(after(300)), Some(200_000));
        // Codex without ADE's hooks says only that a turn ended.
        let typed = Typed::default();
        activity
            .turns
            .completed(["Fix the tests"], true, typed, None);
        assert_eq!(activity.silent(after(900)), None);
    }
}
