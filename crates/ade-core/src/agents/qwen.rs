//! Qwen Code launch, reports and usage (adapters.md 4.4, 5.2, 6.4, 7).

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use ade_platform::{Environment, LaunchSpec};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::claude::{
    Generation, LaunchPlan, LaunchRequest, LaunchedGeneration, UsageRecord, random_uuid,
    version_at_least,
};
use crate::{
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterBinding, AdapterLimit, AdapterLimitKind, AdapterLimitSource,
        AdapterNote, AdapterSession, AdapterSessionMode, AdapterState, AdapterTokens,
        AdapterVerification, ReportArgs,
    },
};

/// The version the recordings come from (adapters.md 4.4 "Version").
pub(crate) const MIN_VERSION: (u32, u32, u32) = (0, 29, 9);
/// The per-launch settings file, named by `QWEN_CODE_SYSTEM_DEFAULTS_PATH`.
pub(crate) const SETTINGS_FILE: &str = "qwen-defaults.json";
/// `SUBSCRIPTION_SIGN_IN_REQUIRED_MESSAGE` of qwen-code v0.29.9, `qwen/subscription-errors.ts`.
pub(crate) const SIGN_IN_REQUIRED: &str =
    "Your login credentials are no longer valid. Run /auth to sign in again.";
const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "Notification",
    "SessionEnd",
];
/// The session file's tail that holds the API error of the prompt that just failed.
const TAIL_BYTES: u64 = 64 * 1024;
/// The HTTP status of an out-of-credits reply from a Qwen subscription gateway.
const PAYMENT_REQUIRED: u64 = 402;
const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;

/// What a report means for the account the generation runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// The 402 `insufficient_quota` of a subscription (accounts.md 4.1).
    QuotaExhausted,
    /// The vendor's sign-in message (accounts.md 1.5).
    SignInExpired,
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
    let (mode, option, id) = if let Some(session) = resume {
        let id = session
            .id
            .as_ref()
            .filter(|id| Uuid::parse_str(id).is_ok())
            .filter(|_| {
                session.verification == AdapterVerification::Verified
                    && session.client == AccountClient::QwenCode
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Qwen resume requires a verified session",
                )
            })?;
        (AdapterSessionMode::Resume, "--resume", id.clone())
    } else {
        (AdapterSessionMode::New, "--session-id", random_uuid()?)
    };
    let home = account
        .home
        .clone()
        .unwrap_or_else(|| owner_home.join(".qwen"));
    // Session files live under the runtime directory (adapters.md 4.4 "Home").
    let runtime = env
        .get(OsStr::new("QWEN_RUNTIME_DIR"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.clone());
    let system_settings = env
        .get(OsStr::new("QWEN_CODE_SYSTEM_SETTINGS_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(default_system_settings);
    let owner_defaults = env
        .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|| system_settings.with_file_name("system-defaults.json"));
    let disabled = [
        load(&system_settings),
        load(&cwd.join(".qwen/settings.json")),
        load(&home.join("settings.json")),
    ]
    .iter()
    .flatten()
    .find_map(|settings| settings["disableAllHooks"].as_bool())
        == Some(true);
    let supported = account
        .client_version
        .as_deref()
        .is_some_and(|version| version_at_least(version, MIN_VERSION));
    if resume.is_some() && (!supported || disabled) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Qwen resume requires enabled hooks and a supported version",
        ));
    }
    let mut args = vec![option.to_owned(), id.clone()];
    if let Some(model) = model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(home) = &account.home {
        env.set("QWEN_HOME", home.as_os_str());
    } else {
        env.remove(OsStr::new("QWEN_HOME"));
    }
    env.set("ADE_TERMINAL_ID", terminal_id);
    env.set("ADE_GENERATION", generation.to_string());
    env.set("ADE_ROLE_ID", role_id);
    env.remove(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH"));
    let mut notes = Vec::new();
    let mut state = AdapterState::Unknown;
    let settings = if !supported {
        notes.push(AdapterNote::UnsupportedVersion);
        None
    } else if disabled {
        notes.push(AdapterNote::HooksDisabled);
        None
    } else {
        notes.extend([AdapterNote::HooksPending, AdapterNote::SessionPending]);
        env.set(
            "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
            generation_dir.join(SETTINGS_FILE).as_os_str(),
        );
        state = AdapterState::Starting;
        Some(defaults(load(&owner_defaults), utf8(forwarder)?, effort))
    };
    let mut recorded_args = args.clone();
    if let Some(prompt) = prompt {
        if prompt.len() > 64 * 1024 || prompt.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Qwen prompt",
            ));
        }
        // One argument, so that a prompt that starts with a dash is not read as a flag.
        args.push(format!("--prompt-interactive={prompt}"));
        recorded_args.push("--prompt-interactive=<prompt>".into());
    }
    let names: Vec<_> = env.names().map(|name| name.to_string_lossy()).collect();
    let recorded = json!({
        "client": AccountClient::QwenCode, "program": account.program, "args": recorded_args,
        "env_names": names, "model": model, "effort": effort, "session_mode": mode,
        "session_id": id, "account_id": account.account_id, "resolved_by": account.resolved_by,
    });
    let binding = AdapterBinding {
        role_id: role_id.into(),
        client: AccountClient::QwenCode,
        session_mode: mode,
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        session: AdapterSession {
            client: AccountClient::QwenCode,
            id: Some(id),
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
    };
    let reports_enabled = settings.is_some();
    Ok(LaunchPlan {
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
            home: runtime,
            previous: resume.cloned(),
            prompt_passed: prompt.is_some(),
            reports_enabled,
        }),
        settings,
        recorded,
    })
}

/// The owner's system defaults, if any, with ADE's hooks appended to theirs and the requested
/// effort as the default for models that have no saved one.
fn defaults(owner: Option<Value>, forwarder: &str, effort: Option<&str>) -> Value {
    let mut settings = owner.unwrap_or_else(|| json!({}));
    let root = settings
        .as_object_mut()
        .expect("`load` returns objects only");
    let hooks = object(root, "hooks");
    for event in EVENTS {
        let entry = json!({"hooks": [{
            "type": "command",
            "command": forwarder,
            "args": ["--ade-hook", "qwen_hook", event],
        }]});
        match hooks.get_mut(*event) {
            Some(Value::Array(entries)) => entries.push(entry),
            _ => {
                hooks.insert((*event).into(), Value::Array(vec![entry]));
            }
        }
    }
    if let Some(effort) = effort {
        object(root, "model").insert("reasoningEffort".into(), effort.into());
    }
    settings
}

fn object<'a>(parent: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    if !parent.get(key).is_some_and(Value::is_object) {
        parent.insert(key.into(), json!({}));
    }
    parent
        .get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("the entry was just made an object")
}

fn default_system_settings() -> PathBuf {
    match std::env::consts::OS {
        "macos" => "/Library/Application Support/QwenCode/settings.json".into(),
        "windows" => "C:\\ProgramData\\qwen-code\\settings.json".into(),
        _ => "/etc/qwen-code/settings.json".into(),
    }
}

fn load(path: &Path) -> Option<Value> {
    serde_json::from_slice::<Value>(&fs::read(path).ok()?)
        .ok()
        .filter(Value::is_object)
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Qwen launch requires a UTF-8 hook path",
        )
    })
}

impl LaunchPlan {
    /// A Qwen Code launch (adapters.md 4.4).
    pub fn build_qwen(request: LaunchRequest<'_>, env: Environment, at: i64) -> io::Result<Self> {
        launch(request, env, at)
    }
}

impl Generation {
    /// The state table of adapters.md 6.4 for an admitted hook report. Session binding is the
    /// caller's (`Generation::report`).
    pub(super) fn qwen_hook(&mut self, event: Option<&str>, report: &ReportArgs, at: i64) {
        use AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};
        let state = match event {
            Some("UserPromptSubmit") => {
                self.binding.last_error = None;
                self.binding.limit = None;
                self.quota_prompt = None;
                Running
            }
            Some("PermissionRequest") => WaitingApproval,
            Some("PostToolUse" | "PostToolUseFailure") if self.binding.state == WaitingApproval => {
                Running
            }
            Some("Stop") => {
                self.quota_prompt = None;
                WaitingInput
            }
            Some("StopFailure") => {
                let body = &report.payload;
                let error = body.get("error").and_then(Value::as_str);
                if body.get("error_details").and_then(Value::as_str) == Some(SIGN_IN_REQUIRED) {
                    self.effects.push(Effect::SignInExpired);
                    self.binding.last_error = Some("authentication_failed".into());
                } else {
                    self.binding.last_error = error.map(str::to_owned);
                    if error == Some("billing_error") {
                        self.quota_prompt = body
                            .get("prompt_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                    }
                }
                if self.quota_prompt.is_some() {
                    self.resolve_quota(at);
                    if self.binding.state == AtLimit {
                        return;
                    }
                }
                WaitingInput
            }
            _ => {
                // The next report after a `billing_error` is another chance to find the record.
                self.resolve_quota(at);
                return;
            }
        };
        self.state(state, at);
    }

    /// A `billing_error` is a limit only when the session file's API error of that prompt has
    /// status 402 (403 and "billing" in a message give the same hook error).
    pub(crate) fn resolve_quota(&mut self, at: i64) {
        let Some(prompt) = self.quota_prompt.clone() else {
            return;
        };
        if self.binding.client != AccountClient::QwenCode
            || self.binding.session.verification != AdapterVerification::Verified
        {
            return;
        }
        let Ok(Some(transcript)) = self.transcript() else {
            return;
        };
        match api_error_status(&transcript.path, &prompt) {
            Some(PAYMENT_REQUIRED) => {
                self.quota_prompt = None;
                self.binding.limit = Some(AdapterLimit {
                    kind: AdapterLimitKind::UsageLimit,
                    resets_at: None,
                    source: AdapterLimitSource::SessionFile,
                });
                self.state(AdapterState::AtLimit, at);
                self.effects.push(Effect::QuotaExhausted);
            }
            Some(_) => self.quota_prompt = None,
            None => {}
        }
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }
}

/// The status of the last `qwen-code.api_error` of `prompt` in the file's tail.
fn api_error_status(path: &Path, prompt: &str) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut tail).ok()?;
    String::from_utf8_lossy(&tail)
        .lines()
        // A tail that starts inside a line has a partial first line.
        .skip(usize::from(start > 0))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["type"] == "system" && row["subtype"] == "ui_telemetry")
        .map(|row| row["systemPayload"]["uiEvent"].clone())
        .filter(|event| {
            event["event.name"] == "qwen-code.api_error" && event["prompt_id"] == prompt
        })
        .filter_map(|event| event["status_code"].as_u64())
        .last()
}

/// One response of a Qwen Code session file (adapters.md 7).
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
    if row["type"] != "assistant" {
        return Ok(None);
    }
    let Some(usage) = row.get("usageMetadata").filter(|usage| !usage.is_null()) else {
        return Ok(None);
    };
    let count = |key: &str| {
        usage
            .get(key)
            .map_or(Ok(0), |value: &Value| value.as_u64().ok_or(()))
    };
    let (prompt, cached) = (
        count("promptTokenCount")?,
        count("cachedContentTokenCount")?,
    );
    let (candidates, thoughts, total) = (
        count("candidatesTokenCount")?,
        count("thoughtsTokenCount")?,
        count("totalTokenCount")?,
    );
    // The total decides whether the reasoning is inside the candidates (adapters.md 7).
    let output = match total.checked_sub(prompt) {
        Some(derived) if derived >= candidates => derived,
        _ => candidates,
    };
    let model = row["model"].as_str().or(launch_model).unwrap_or_default();
    let millis = row["timestamp"]
        .as_str()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map_or(at, |date| date.timestamp_millis());
    Ok(Some(UsageRecord {
        id: row["uuid"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(())?
            .into(),
        model: model.into(),
        hour: millis.div_euclid(3_600_000) * 3_600_000,
        tokens: AdapterTokens {
            input_tokens: prompt.saturating_sub(cached),
            cache_read_tokens: cached,
            cache_write_tokens: 0,
            output_tokens: output,
            reasoning_tokens: usage.get("thoughtsTokenCount").map(|_| thoughts),
        },
    }))
}
