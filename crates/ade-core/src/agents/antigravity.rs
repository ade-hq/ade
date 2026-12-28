//! Antigravity CLI launch, reports and usage (adapters.md 4.5, 5.2, 6.5, 7).

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use ade_platform::{Environment, LaunchSpec, quote_hook_argument};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    claude::{
        Confirmation, Generation, LaunchPlan, LaunchRequest, LaunchedGeneration,
        SessionStartEvidence, StartSource, UsageRecord, version_at_least,
    },
    refused::{Refused, Route},
    turn_end::{Named, OwnTask, TaskKind, TurnOutcome},
};
use crate::{
    supervisor::timestamp,
    wire::{
        JsonObject,
        accounts::AccountKind,
        agents::{
            AccountClient, AdapterBinding, AdapterBoundBy, AdapterLimit, AdapterLimitKind,
            AdapterLimitSource, AdapterNote, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterTokens, AdapterVerification, ReportArgs,
        },
    },
};

/// The first version that runs an agent's commands in its project whatever the folders are called.
/// Before it they ran in the first folder by name, in a person's home `WORKSPACE_DIR`, which is gone
/// after the launch, so that every command of a resumed session failed (ADE-644).
const MIN_VERSION: (u32, u32, u32) = (1, 5, 32);
/// The per-launch settings file, passed with `--settings`.
pub(crate) const SETTINGS_FILE: &str = "agy-settings.json";
/// The folder passed with `--add-dir`: a workspace that holds ADE's hooks plugin.
pub(crate) const WORKSPACE_DIR: &str = "agy-workspace";
const PLUGIN_DIR: &str = ".agents/plugins/ade";
/// The introduction, relative to the plugin (adapters.md 4.6).
const RULE_FILE: &str = "rules/introduction.md";
/// The answer language, relative to the plugin (adapters.md 2.1.2).
const LANGUAGE_FILE: &str = "rules/AGENTS.md";
const EVENTS: &[&str] = &[
    "SessionStart",
    "PreInvocation",
    "PostInvocation",
    "PreToolUse",
    "PostToolUse",
    "Stop",
];
/// The events a matcher belongs to (adapters.md 4.5 "Reports").
const TOOL_EVENTS: &[&str] = &["PreToolUse", "PostToolUse"];
const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;
const SETTINGS_BYTES: u64 = 1024 * 1024;

/// Variables that send an Antigravity CLI request to a Gemini API key or to Google Cloud
/// credentials instead of the Google sign-in. A subscription launch removes them on every
/// version (accounts.md 1.7; the pages are cited in adapters.md 4.5):
/// `GEMINI_API_KEY` and `GOOGLE_GEMINI_BASE_URL` (install, "Using a Gemini API key" and "Point
/// the CLI to a custom endpoint"), `GOOGLE_API_KEY` (named there as having no effect, removed
/// so that a later release reading it cannot change the route), `AGY_ADC_AUTH` and
/// `GOOGLE_CLOUD_QUOTA_PROJECT` (enterprise, "Setting up Application Default Credentials"),
/// `GOOGLE_APPLICATION_CREDENTIALS` (the standard ADC file location) and the SDK's
/// `GOOGLE_GENAI_USE_VERTEXAI` and `GOOGLE_GENAI_USE_ENTERPRISE` (install, "Programmatic
/// authentication"). `GOOGLE_CLOUD_PROJECT` and `GOOGLE_CLOUD_LOCATION` only qualify an ADC
/// route that `AGY_ADC_AUTH` or an SDK switch has to turn on, and stay.
pub(crate) const KEY_AND_ADC_VARIABLES: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "AGY_ADC_AUTH",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GOOGLE_GENAI_USE_ENTERPRISE",
];

/// Where the CLI keeps its conversations: `.gemini/antigravity-cli` of the OS user's home.
pub(crate) fn agy_home(owner_home: &Path) -> PathBuf {
    owner_home.join(".gemini").join("antigravity-cli")
}

/// The files of a generation that ADE wrote, relative to its directory, for the clean-up.
pub(crate) fn generated_files() -> [PathBuf; 5] {
    [
        PathBuf::from(SETTINGS_FILE),
        Path::new(WORKSPACE_DIR)
            .join(PLUGIN_DIR)
            .join("plugin.json"),
        Path::new(WORKSPACE_DIR).join(PLUGIN_DIR).join("hooks.json"),
        Path::new(WORKSPACE_DIR).join(PLUGIN_DIR).join(RULE_FILE),
        Path::new(WORKSPACE_DIR)
            .join(PLUGIN_DIR)
            .join(LANGUAGE_FILE),
    ]
}

/// The folders under the generation's directory, deepest first.
pub(crate) fn generated_dirs() -> [PathBuf; 5] {
    let plugin = Path::new(WORKSPACE_DIR).join(PLUGIN_DIR);
    [
        plugin.join("rules"),
        plugin.clone(),
        plugin
            .parent()
            .expect("a plugin folder has a parent")
            .into(),
        Path::new(WORKSPACE_DIR).join(".agents"),
        PathBuf::from(WORKSPACE_DIR),
    ]
}

/// Whether this version of the client works with ADE's settings and resumes a session
/// (adapters.md 4.5 "Version").
pub(crate) fn supported(version: Option<&str>) -> bool {
    version.is_some_and(|version| version_at_least(version, MIN_VERSION))
}

/// `MIN_VERSION` as the client prints it.
pub(crate) fn min_version() -> String {
    let (major, minor, patch) = MIN_VERSION;
    format!("{major}.{minor}.{patch}")
}

pub(crate) fn launch(
    request: LaunchRequest<'_>,
    mut env: Environment,
    at: i64,
) -> io::Result<LaunchPlan> {
    let LaunchRequest {
        terminal_id,
        role_id,
        generation,
        cwd,
        owner_home,
        account,
        resume,
        model,
        effort,
        prompt,
        forwarder,
        generation_dir,
        ..
    } = request;
    let (mode, id) = match resume {
        Some(session) => {
            let id = session
                .id
                .as_ref()
                .filter(|id| Uuid::parse_str(id).is_ok())
                .filter(|_| {
                    session.verification == AdapterVerification::Verified
                        && session.client == AccountClient::Antigravity
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Antigravity resume requires a verified session",
                    )
                })?;
            (AdapterSessionMode::Resume, Some(id.clone()))
        }
        None => (AdapterSessionMode::New, None),
    };
    let supported = supported(account.client_version.as_deref());
    if resume.is_some() && !supported {
        return Err(Refused::ClientTooOld.into());
    }
    let subscription = account.kind == AccountKind::Subscription;
    let home = agy_home(owner_home);
    if subscription {
        for name in KEY_AND_ADC_VARIABLES {
            env.remove(std::ffi::OsStr::new(name));
        }
        // Without the per-launch override (before `MIN_VERSION`, or a version that could not be read)
        // the owner's own files could still route the launch to a key or to Cloud credentials.
        if !supported {
            let routes = owner_routes(&home, owner_home);
            if !routes.is_empty() {
                return Err(Refused::BillingRoute(routes).into());
            }
        }
    }
    env.set("ADE_TERMINAL_ID", terminal_id);
    env.set("ADE_GENERATION", generation.to_string());
    env.set("ADE_ROLE_ID", role_id);
    env.remove(std::ffi::OsStr::new("ADE_CHAIN_STATUSLINE"));
    let mut args: Vec<String> = Vec::new();
    let mut notes = Vec::new();
    let mut state = AdapterState::Unknown;
    let mut settings = None;
    let mut files = Vec::new();
    if supported {
        notes.extend([AdapterNote::HooksPending, AdapterNote::SessionPending]);
        state = AdapterState::Starting;
        let owner_line = settings_at(&home.join("settings.json"))
            .ok()
            .flatten()
            .and_then(|owner| owner.get("statusLine").cloned())
            .filter(|line| line.is_object() && line["enabled"] != false);
        if let Some(command) = owner_line
            .as_ref()
            .and_then(|line| line["command"].as_str())
        {
            env.set("ADE_CHAIN_STATUSLINE", command);
        }
        let workspace = generation_dir.join(WORKSPACE_DIR);
        let forwarder = utf8(forwarder)?;
        settings = Some(settings_file(forwarder, owner_line.as_ref(), subscription));
        files = plugin_files(forwarder);
        args.extend([
            "--settings".into(),
            utf8(&generation_dir.join(SETTINGS_FILE))?.into(),
            "--add-dir".into(),
            utf8(&workspace)?.into(),
        ]);
    } else {
        notes.push(AdapterNote::UnsupportedVersion);
    }
    if let Some(id) = &id {
        args.extend(["--conversation".into(), id.clone()]);
    }
    if let Some(model) = model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    let mut recorded_args = args.clone();
    if let Some(prompt) = prompt {
        if prompt.len() > 64 * 1024 || prompt.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Antigravity prompt",
            ));
        }
        // One argument, so that a prompt that starts with a dash is not read as a flag.
        args.push(format!("--prompt-interactive={prompt}"));
        recorded_args.push("--prompt-interactive=<prompt>".into());
    }
    let names: Vec<_> = env.names().map(|name| name.to_string_lossy()).collect();
    let recorded = json!({
        "client": AccountClient::Antigravity, "program": account.program, "args": recorded_args,
        "adapter_version": AccountClient::Antigravity.definition().adapter.version(),
        "env_names": names, "model": model, "effort": effort, "session_mode": mode,
        "session_id": id, "account_id": account.account_id, "resolved_by": account.resolved_by,
    });
    let binding = AdapterBinding {
        role_id: role_id.into(),
        client: AccountClient::Antigravity,
        session_mode: mode,
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        session: AdapterSession {
            client: AccountClient::Antigravity,
            id,
            bound_by: None,
            verification: AdapterVerification::Pending,
            resumable: false,
            bound_at: None,
        },
        state,
        state_since: timestamp(at),
        idle_confirmed_at: None,
        limit: None,
        last_error: None,
        usage: None,
        notes,
        gate_stop: None,
        profile: None,
    };
    let reports_enabled = settings.is_some();
    Ok(LaunchPlan {
        managed_prompt: None,
        antigravity_pin: None,
        spec: LaunchSpec {
            program: account.program.clone(),
            args: args.into_iter().map(Into::into).collect(),
            cwd: cwd.into(),
            env,
            tag: format!("{terminal_id}:{generation}"),
            sandbox: None,
        },
        generation: Generation::launched(LaunchedGeneration {
            binding,
            generation,
            home,
            previous: resume.cloned(),
            prompt_passed: prompt.is_some(),
            reports_enabled,
        }),
        settings,
        files,
        texts: Vec::new(),
        recorded,
    })
}

/// `--settings`: the status line, and on a subscription account an empty provider so that the
/// owner's `modelProvider` cannot move the launch to a key (adapters.md 4.5 "Provider").
fn settings_file(forwarder: &str, owner_line: Option<&Value>, subscription: bool) -> Value {
    let command = quote_hook_argument(forwarder);
    let mut line = json!({
        "type": "command",
        "command": format!("{command} --ade-hook antigravity_hook statusline"),
    });
    for field in ["padding", "stack_with_default"] {
        if let Some(value) = owner_line.and_then(|line| line.get(field)) {
            line[field] = value.clone();
        }
    }
    let mut settings = json!({ "statusLine": line });
    if subscription {
        settings["modelProvider"] = json!("");
    }
    settings
}

/// The workspace plugin: a manifest and one hook group (adapters.md 4.5 "Reports").
fn plugin_files(forwarder: &str) -> Vec<(PathBuf, Value)> {
    let command = quote_hook_argument(forwarder);
    let hooks = EVENTS
        .iter()
        .map(|event| {
            let handler = json!({
                "type": "command",
                "command": format!("{command} --ade-hook antigravity_hook {event}"),
                "timeout": 5,
            });
            let entry = if TOOL_EVENTS.contains(event) {
                json!([{ "matcher": "", "hooks": [handler] }])
            } else {
                json!([handler])
            };
            ((*event).to_owned(), entry)
        })
        .collect::<serde_json::Map<_, _>>();
    let dir = Path::new(WORKSPACE_DIR).join(PLUGIN_DIR);
    vec![
        (
            dir.join("plugin.json"),
            json!({
                "name": "ade",
                "displayName": "ADE",
                "version": "1.0.0",
                "description": "Reports of this session to ADE",
            }),
        ),
        (dir.join("hooks.json"), json!({ "ade": hooks })),
    ]
}

/// An always-on rule of the workspace plugin: its place in the generation's directory and its text.
/// The vendor documents plugin rules; ADE has not recorded one in a run (adapters.md 4.6).
pub(super) fn introduction_rule(text: &str) -> (PathBuf, String) {
    (
        Path::new(WORKSPACE_DIR).join(PLUGIN_DIR).join(RULE_FILE),
        format!(
            "---\ntrigger: always_on\ndescription: \"The project and the app this agent runs in\"\n---\n\n{text}\n"
        ),
    )
}

/// The rule of the answer language, `name` in English. No run with one is recorded yet
/// (adapters.md 2.1.2).
pub(super) fn language_rule(name: &str) -> (PathBuf, String) {
    (
        Path::new(WORKSPACE_DIR)
            .join(PLUGIN_DIR)
            .join(LANGUAGE_FILE),
        format!("Always answer in {name}.\n"),
    )
}

impl LaunchPlan {
    /// An Antigravity CLI launch (adapters.md 4.5).
    pub fn build_antigravity(
        request: LaunchRequest<'_>,
        env: Environment,
        at: i64,
    ) -> io::Result<Self> {
        launch(request, env, at)
    }
}

/// What in the owner's own files sends the CLI to a key or to Cloud credentials: `modelProvider`
/// in the CLI's `settings.json` (a Gemini API key), or `userSettings.enableAdc` in
/// `~/.gemini/config/config.json` (ADC, documented there for the App and IDE).
fn owner_routes(cli_home: &Path, owner_home: &Path) -> Vec<Route> {
    let provider = settings_at(&cli_home.join("settings.json"))
        .ok()
        .flatten()
        .is_some_and(|settings| text(&settings["modelProvider"]).is_some());
    let cloud = adc_enabled(owner_home).unwrap_or(false);
    [
        provider.then_some(Route::ModelProvider),
        cloud.then_some(Route::GoogleCloud),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(crate) fn credits_enabled(cli_home: &Path) -> io::Result<bool> {
    let settings = settings_at(&cli_home.join("settings.json"))?;
    opt_bool(
        settings
            .as_ref()
            .and_then(|settings| settings.get("useG1Credits")),
    )
}

pub(crate) fn adc_enabled(owner_home: &Path) -> io::Result<bool> {
    let config = settings_at(&owner_home.join(".gemini/config/config.json"))?;
    let Some(settings) = config
        .as_ref()
        .and_then(|config| config.get("userSettings"))
    else {
        return Ok(false);
    };
    if !settings.is_object() {
        return Err(bad_settings());
    }
    opt_bool(settings.get("enableAdc"))
}

fn opt_bool(value: Option<&Value>) -> io::Result<bool> {
    value.map_or(Ok(false), |value| value.as_bool().ok_or_else(bad_settings))
}

fn settings_at(path: &Path) -> io::Result<Option<Value>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match fs::symlink_metadata(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
                Ok(_) => Err(bad_settings()),
            };
        }
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > SETTINGS_BYTES {
        return Err(bad_settings());
    }
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > SETTINGS_BYTES {
        return Err(bad_settings());
    }
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object)
        .map(Some)
        .ok_or_else(bad_settings)
}

fn bad_settings() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Antigravity settings")
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Antigravity launch requires UTF-8 settings and hook paths",
        )
    })
}

/// `<dir>` of `<dir>/brain/<id>/.system_generated/logs/<file>.jsonl`, for a path that has the
/// layout of a conversation's logs.
pub(crate) fn reported_root(reported: &Path, id: &str) -> Option<PathBuf> {
    let logs = reported
        .parent()
        .filter(|p| p.file_name() == Some("logs".as_ref()))?;
    let generated = logs
        .parent()
        .filter(|p| p.file_name() == Some(".system_generated".as_ref()))?;
    let conversation = generated
        .parent()
        .filter(|p| p.file_name().is_some_and(|name| name == id))?;
    let brain = conversation
        .parent()
        .filter(|p| p.file_name() == Some("brain".as_ref()))?;
    brain.parent().map(Path::to_path_buf)
}

/// The conversation id of a path of the form `<dir>/brain/<id>/.system_generated/logs/<file>`:
/// the conversation's folder, because every conversation's file has the same name.
pub(crate) fn conversation_of(path: &Path) -> Option<&str> {
    let conversation = path.parent()?.parent()?.parent()?;
    let id = conversation.file_name()?.to_str()?;
    (conversation.parent()?.file_name()? == "brain" && Uuid::parse_str(id).is_ok()).then_some(id)
}

/// `<root>/brain/<id>/.system_generated/logs/transcript.jsonl`.
pub(crate) fn transcript_path(root: &Path, id: &str) -> PathBuf {
    root.join("brain")
        .join(id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl")
}

static NULL: Value = Value::Null;

/// A non-empty string value.
fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// A top-level field of a report's payload, `null` when absent.
fn field<'a>(body: &'a JsonObject, key: &str) -> &'a Value {
    body.get(key).unwrap_or(&NULL)
}

/// Whether a status line shows the client's permission dialog.
pub(crate) fn dialog_open(body: &JsonObject) -> bool {
    field(body, "agent_state") == "tool_use"
        && field(body, "tool_confirmation_pending").as_bool() == Some(true)
}

/// Whether a status line shows the client idle, and then whether a subagent still works. One that
/// has ended stays in the list with another status.
pub(crate) fn idle_beside_subagent(body: &JsonObject) -> Option<bool> {
    (field(body, "agent_state") == "idle").then(|| {
        let subagents = field(body, "subagents").as_array();
        subagents.is_some_and(|all| all.iter().any(|one| one["status"] == "running"))
    })
}

/// Whether a tool hook is about the agent's own question, which the status line shows like any tool.
pub(crate) fn asks_person(body: &JsonObject) -> bool {
    field(body, "toolCall")["name"] == "ask_question"
}

impl Generation {
    /// The state table of adapters.md 6.5 for an admitted report of the launched process,
    /// with the binding rules of 5.2. Returns whether the report counts.
    pub(super) fn antigravity_report(&mut self, report: &ReportArgs, at: i64) -> bool {
        if report.truncated {
            return false;
        }
        let body = &report.payload;
        let event = report.event.as_deref();
        let status = event == Some("statusline");
        let id = text(if status {
            field(body, "conversation_id")
        } else {
            field(body, "conversationId")
        });
        if !status
            && let (Some(own), Some(root)) = (
                text(field(body, "conversationId")),
                text(field(body, "rootConversationId")),
            )
            && own != root
        {
            // A subagent's conversation: not the session ADE is bound to.
            return false;
        }
        let path = (!status)
            .then(|| text(field(body, "transcriptPath")).map(PathBuf::from))
            .flatten();
        if self.confirmation.is_none() {
            if self.binding.session_mode == AdapterSessionMode::New {
                if !status && event == Some("SessionStart") {
                    let Some(seen) = id.filter(|id| Uuid::parse_str(id).is_ok()) else {
                        return false;
                    };
                    self.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
                        generation: self.generation,
                        source: StartSource::Startup,
                        session_id: seen.into(),
                        transcript_path: path,
                    }));
                    self.bind(seen, AdapterBoundBy::Launch, at);
                    self.state(AdapterState::Running, at);
                    return true;
                }
            } else if let Some(seen) = id {
                let expected = self.binding.session.id.clone();
                let evidence = SessionStartEvidence {
                    generation: self.generation,
                    source: StartSource::Resume,
                    session_id: seen.into(),
                    transcript_path: path,
                };
                if expected.as_deref() != Some(seen) {
                    self.confirmation = Some(Confirmation::Mismatch(evidence));
                    self.unverify(at);
                    self.binding.notes.push(AdapterNote::ResumeUnconfirmed);
                    return false;
                }
                self.confirmation = Some(Confirmation::Confirmed(evidence));
                self.bind(seen, AdapterBoundBy::Launch, at);
            }
        } else {
            if self.binding.session.verification != AdapterVerification::Verified {
                return false;
            }
            if let Some(seen) = id
                && Some(seen) != self.binding.session.id.as_deref()
            {
                self.unverify(at);
                return false;
            }
            if let (Some(Confirmation::Confirmed(evidence)), Some(path)) =
                (&mut self.confirmation, path)
                && evidence.transcript_path.is_none()
                && id == Some(evidence.session_id.as_str())
            {
                evidence.transcript_path = Some(path);
            }
            if !status && event == Some("SessionStart") {
                return true;
            }
        }
        if status {
            self.antigravity_status(body, at);
        } else {
            self.antigravity_hook(event, body, at);
        }
        true
    }

    fn antigravity_status(&mut self, body: &JsonObject, now: i64) {
        use AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};
        let verified = self.binding.session.verification == AdapterVerification::Verified;
        self.quota_reset = exhausted_until(field(body, "quota"));
        if verified && let Some(effort) = field(body, "model")["effort"].as_str() {
            self.binding.effort = Some(effort.into());
        }
        let at_limit = self.binding.state == AtLimit;
        let state = match field(body, "agent_state").as_str() {
            Some("working" | "reviewing") => {
                self.binding.last_error = None;
                self.binding.limit = None;
                Running
            }
            Some("tool_use") if dialog_open(body) => WaitingApproval,
            Some("tool_use") => Running,
            Some("idle" | "error") if !at_limit => {
                // Escape ends a turn without a `Stop`; only the status line shows it.
                if matches!(self.binding.state, Running | WaitingApproval) {
                    self.turn.over(now);
                }
                WaitingInput
            }
            Some("authenticating") if verified && !at_limit => WaitingInput,
            _ => return,
        };
        self.state(state, now);
    }

    fn antigravity_hook(&mut self, event: Option<&str>, body: &JsonObject, now: i64) {
        use AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};
        match event {
            Some("PreToolUse" | "PostToolUse") => self.turn.began(),
            Some("Stop") => self.antigravity_stop(body, now),
            _ => {}
        }
        let state = match event {
            Some("PreInvocation") => {
                self.turn.forget_named();
                self.binding.last_error = None;
                self.binding.limit = None;
                Running
            }
            Some("PostToolUse") if self.binding.state == WaitingApproval => Running,
            Some("Stop") if field(body, "terminationReason").as_str() == Some("ERROR") => {
                let error = field(body, "error").as_str().unwrap_or_default();
                if is_rate_limit(error) {
                    let resets_at = self.quota_reset.filter(|reset| *reset > now);
                    self.binding.last_error = Some("rate_limit".into());
                    self.binding.limit = Some(AdapterLimit {
                        kind: if resets_at.is_some() {
                            AdapterLimitKind::UsageLimit
                        } else {
                            AdapterLimitKind::RateLimit
                        },
                        resets_at: resets_at.map(timestamp),
                        source: AdapterLimitSource::Forwarder,
                    });
                    AtLimit
                } else {
                    self.binding.last_error = Some(
                        if is_signed_out(error) {
                            "authentication_failed"
                        } else {
                            "error"
                        }
                        .into(),
                    );
                    WaitingInput
                }
            }
            Some("Stop") if field(body, "fullyIdle").as_bool() != Some(false) => WaitingInput,
            _ => return,
        };
        self.state(state, now);
    }
}

impl Generation {
    /// What a `Stop` says of the turn's end (https://antigravity.google/docs/hooks). `fullyIdle:
    /// false` comes beside a command and beside a subagent, and names neither.
    fn antigravity_stop(&mut self, body: &JsonObject, now: i64) {
        let error = field(body, "error").as_str().unwrap_or_default();
        let (outcome, code) = match field(body, "terminationReason").as_str() {
            Some("ERROR") if is_rate_limit(error) => (TurnOutcome::Failed, Some("rate_limit")),
            Some("ERROR") if is_signed_out(error) => {
                (TurnOutcome::SignedOut, Some("authentication_failed"))
            }
            Some("ERROR") => (TurnOutcome::Failed, Some("error")),
            Some("USER_CANCELED") => (TurnOutcome::Interrupted, None),
            Some("NO_TOOL_CALL") => (TurnOutcome::Done, None),
            _ => (TurnOutcome::Over, None),
        };
        let tasks = (field(body, "fullyIdle").as_bool() == Some(false)).then_some(OwnTask {
            id: None,
            kind: TaskKind::Other,
            since: now,
            listens: false,
            awaits_more: false,
        });
        let named = Named {
            tasks: tasks.into_iter().collect(),
            ..Named::default()
        };
        self.turn.ended_by_client(
            now,
            outcome,
            code,
            named,
            self.binding.limit.is_some() || self.binding.state == AdapterState::AtLimit,
        );
    }
}

fn is_rate_limit(error: &str) -> bool {
    error.contains("Error 429") || error.contains("RESOURCE_EXHAUSTED")
}

fn is_signed_out(error: &str) -> bool {
    error.contains("Error 401") || error.contains("UNAUTHENTICATED")
}

/// The latest reset of a quota bucket with nothing left: `remaining_fraction` or
/// `remaining_amount` at 0, not `disabled`, with an RFC 3339 `reset_time`.
fn exhausted_until(quota: &Value) -> Option<i64> {
    quota
        .as_object()?
        .values()
        .filter(|bucket| bucket["disabled"].as_bool() != Some(true))
        .filter(|bucket| {
            ["remaining_fraction", "remaining_amount"]
                .iter()
                .any(|key| bucket[*key].as_f64().is_some_and(|left| left <= 0.0))
        })
        .filter_map(|bucket| {
            chrono::DateTime::parse_from_rfc3339(bucket["reset_time"].as_str()?)
                .ok()
                .map(|date| date.timestamp_millis())
        })
        .max()
}

/// One step of an Antigravity conversation file (adapters.md 7).
pub(crate) fn decode(
    line: &[u8],
    launch_model: Option<&str>,
    at: i64,
) -> Result<Option<UsageRecord>, ()> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    if line.len() as u64 > MAX_RECORD_BYTES {
        return Err(());
    }
    let row: Value = serde_json::from_slice(line).map_err(|_| ())?;
    if !row.is_object() {
        return Err(());
    }
    if row["type"] != "PLANNER_RESPONSE" {
        return Ok(None);
    }
    let count = |key: &str| match row.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or(()),
    };
    let (input, cached, output) = (
        count("input_tokens")?,
        count("cache_read_tokens")?,
        count("output_tokens")?,
    );
    // A step with no counts is not a response that was billed.
    if input.is_none() && cached.is_none() && output.is_none() {
        return Ok(None);
    }
    let step = row["step_index"].as_u64().ok_or(())?;
    let model = row["model"].as_str().or(launch_model).unwrap_or_default();
    let millis = row["created_at"]
        .as_str()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map_or(at, |date| date.timestamp_millis());
    Ok(Some(UsageRecord {
        id: step.to_string(),
        model: model.into(),
        hour: millis.div_euclid(3_600_000) * 3_600_000,
        at: millis,
        tokens: AdapterTokens {
            input_tokens: input.unwrap_or(0),
            cache_read_tokens: cached.unwrap_or(0),
            cache_write_tokens: 0,
            output_tokens: output.unwrap_or(0),
            reasoning_tokens: None,
        },
    }))
}
