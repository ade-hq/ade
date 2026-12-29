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

use super::{
    claude::{
        Generation, LaunchPlan, LaunchRequest, LaunchedGeneration, UsageRecord, random_uuid,
        version_at_least,
    },
    overload::{Evidence, FailedTurn, OVERLOADED},
    refused::Refused,
    turn_end::{Named, OwnTask, TaskKind, TurnOutcome, WakeUp},
};
use crate::{
    supervisor::timestamp,
    wire::{
        JsonObject,
        accounts::{AccountKind, parse_limit_timestamp},
        agents::{
            AccountClient, AdapterBinding, AdapterLimit, AdapterLimitKind, AdapterLimitSource,
            AdapterNote, AdapterSession, AdapterSessionMode, AdapterState, AdapterTokens,
            AdapterVerification, ReportArgs,
        },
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
/// qw-src `auth-type.ts` `AuthType.QWEN_SUBSCRIPTION`, the `auth_type` of the telemetry event.
const SUBSCRIPTION_AUTH: &str = "qwen-subscription";
/// The start of both texts of `formatSubscriptionQuotaDisplay` (weekly and plain credits).
const SUBSCRIPTION_QUOTA_TEXT: &str = "You've used up your";
const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;

/// What a report means for the account the generation runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// The 402 `insufficient_quota` of a subscription (accounts.md 4.1).
    QuotaExhausted,
    /// The vendor's sign-in message (accounts.md 1.5).
    SignInExpired,
    /// The owner signed in again in the running session (`auth_success`): an `expired` mark of
    /// the adapter's own is lifted.
    SignedIn,
    /// A turn of the session succeeded on the Qwen subscription (the success record's auth type
    /// is `qwen-subscription`): a reached quota reading and an `expired` mark of the adapter's
    /// own are lifted (accounts.md 4.1).
    TurnSucceeded,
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
    let sources = Sources::new(&env, cwd, &global_dir(owner_home, account.home.as_deref()));
    // Session files live under the runtime directory (adapters.md 4.4 "Home").
    let runtime = runtime_dir(&env, cwd, owner_home, account.home.as_deref());
    // The owner's defaults file is read the way Qwen reads it. One that exists and cannot be
    // read is left alone: Qwen is not pointed at a replacement that would hide it.
    let owner = read_settings(&sources.defaults);
    let disabled = sources
        .layers()
        .iter()
        .flatten()
        .find_map(|settings| settings["disableAllHooks"].as_bool())
        == Some(true);
    let supported = account
        .client_version
        .as_deref()
        .is_some_and(|version| version_at_least(version, MIN_VERSION));
    // His defaults are never copied into a generation file when they hold a literal MCP
    // credential (section 5): the launch is then plain, and his file stays where it is.
    let credential = owner
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .is_some_and(super::memory::holds_literal_credential);
    let unreadable = owner.is_err() || credential;
    if resume.is_some() {
        if !supported {
            return Err(Refused::ClientTooOld.into());
        }
        if disabled {
            return Err(Refused::HooksDisabled.into());
        }
        if unreadable {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Qwen resume requires a system defaults file that ADE can use",
            ));
        }
    }
    let mut args = vec![option.to_owned(), id.clone()];
    if let Some(model) = model {
        args.extend(["--model".into(), model.into()]);
    }
    // A subscription account's launch is routed to the subscription sign-in, whatever provider the
    // home's `settings.json` selected: the flag outranks `security.auth.selectedType` (qw-src
    // `config.ts` `selectedAuthType`, `parse-arguments.ts` `auth-type`; adapters.md 4.4).
    // The flag is left out when the home's settings already select the subscription: the launch
    // is then as before, and Qwen's startup model fallback keeps working, which a flag turns off.
    // `settings.json` is settings, not a credential.
    let selects_subscription = load(&sources.user)
        .is_some_and(|settings| settings["security"]["auth"]["selectedType"] == SUBSCRIPTION_AUTH);
    if account.kind == AccountKind::Subscription && !selects_subscription {
        args.extend(["--auth-type".into(), SUBSCRIPTION_AUTH.into()]);
    }
    if let Some(home) = &account.home {
        env.set("QWEN_HOME", home.as_os_str());
    } else {
        env.remove(OsStr::new("QWEN_HOME"));
    }
    env.set("ADE_TERMINAL_ID", terminal_id);
    env.set("ADE_GENERATION", generation.to_string());
    env.set("ADE_ROLE_ID", role_id);
    let mut notes = Vec::new();
    let mut state = AdapterState::Unknown;
    let settings = if !supported {
        notes.push(AdapterNote::UnsupportedVersion);
        None
    } else if disabled || unreadable {
        // The role has the process exit only; the owner's own files keep working as they are.
        notes.push(AdapterNote::HooksDisabled);
        None
    } else {
        notes.extend([AdapterNote::HooksPending, AdapterNote::SessionPending]);
        env.set(
            "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
            generation_dir.join(SETTINGS_FILE).as_os_str(),
        );
        state = AdapterState::Starting;
        Some(defaults(owner.ok().flatten(), utf8(forwarder)?, effort))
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
    let mut recorded = json!({
        "client": AccountClient::QwenCode, "program": account.program, "args": recorded_args,
        "adapter_version": AccountClient::QwenCode.definition().adapter.version(),
        "env_names": names, "model": model, "effort": effort, "session_mode": mode,
        "session_id": id, "account_id": account.account_id, "resolved_by": account.resolved_by,
    });
    if credential {
        recorded["owner_defaults_credential"] = Value::Bool(true);
    }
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
            home: runtime,
            previous: resume.cloned(),
            prompt_passed: prompt.is_some(),
            reports_enabled,
        }),
        settings,
        files: Vec::new(),
        texts: Vec::new(),
        recorded,
    })
}

/// The owner's system defaults file as Qwen reads it, for a launch that gets only the memory entry
/// (hooks off): `Some` with the owner's content (an empty object when there is none), `None` when
/// a file exists and cannot be read, which is left alone.
pub(crate) fn owner_defaults(
    env: &Environment,
    cwd: &Path,
    owner_home: &Path,
    account_home: Option<&Path>,
) -> Option<Value> {
    let sources = Sources::new(env, cwd, &global_dir(owner_home, account_home));
    read_settings(&sources.defaults)
        .ok()
        .map(|settings| settings.unwrap_or_else(|| json!({})))
}

/// The names of the MCP servers any of Qwen's four settings layers defines (system settings,
/// workspace, user, system defaults), read as Qwen reads them: comments allowed. A higher layer
/// that has a name wins over ADE's entry of that name, so the name rule (homes.md 2.5) looks at all.
pub(crate) fn mcp_names(
    env: &Environment,
    cwd: &Path,
    owner_home: &Path,
    account_home: Option<&Path>,
) -> Vec<String> {
    let sources = Sources::new(env, cwd, &global_dir(owner_home, account_home));
    sources
        .layers()
        .into_iter()
        .flatten()
        .filter_map(|layer| {
            layer
                .get("mcpServers")
                .and_then(Value::as_object)
                .map(|servers| servers.keys().cloned().collect::<Vec<_>>())
        })
        .flatten()
        .collect()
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

/// Qwen's own reading of a settings file: a leading byte order mark and `//` and `/* */`
/// comments are accepted (`JSON.parse(stripJsonComments(stripUtf8Bom(content)))`, qw-src
/// `settings.ts` `loadAndMigrate`). A file that is absent is `Ok(None)`; one that exists and
/// does not read as a JSON object is `Err`.
pub(super) fn read_settings(path: &Path) -> Result<Option<Value>, ()> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let text = String::from_utf8(bytes).map_err(|_| ())?;
    match serde_json::from_str::<Value>(&strip_comments(&text)) {
        Ok(value) if value.is_object() => Ok(Some(value)),
        _ => Err(()),
    }
}

/// The settings a file holds, when it reads (see `read_settings`).
fn load(path: &Path) -> Option<Value> {
    read_settings(path).ok().flatten()
}

/// The names of the models that an account's own settings list, without those that this computer
/// serves. Settings that do not read list none.
pub(crate) fn served_elsewhere(home: &Path) -> Vec<String> {
    let settings = load(&home.join("settings.json"));
    let providers = (settings.as_ref()).and_then(|settings| settings["modelProviders"].as_object());
    providers
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_array)
        .flatten()
        .filter(|model| !model["baseUrl"].as_str().is_some_and(on_this_computer))
        .filter_map(|model| model["id"].as_str().map(str::to_owned))
        .collect()
}

fn on_this_computer(address: &str) -> bool {
    match url::Url::parse(address)
        .ok()
        .as_ref()
        .and_then(url::Url::host)
    {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => false,
    }
}

/// What `strip-json-comments` does with its defaults: comments outside strings are removed
/// (a line comment keeps its line break), and so is a leading byte order mark.
pub(crate) fn strip_comments(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek().copied()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                while chars
                    .peek()
                    .is_some_and(|next| !matches!(next, '\n' | '\r'))
                {
                    chars.next();
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = '\0';
                for next in chars.by_ref() {
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
                // A comment between two tokens still separates them.
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// The settings files Qwen merges, as paths (adapters.md 4.4).
struct Sources {
    system: PathBuf,
    defaults: PathBuf,
    workspace: PathBuf,
    user: PathBuf,
}

impl Sources {
    fn new(env: &Environment, cwd: &Path, global: &Path) -> Self {
        // Qwen opens these two paths as given, so a relative one means its own working
        // directory, which is the role's (`join` keeps an absolute path as it is).
        let system = env
            .get(OsStr::new("QWEN_CODE_SYSTEM_SETTINGS_PATH"))
            .filter(|path| !path.is_empty())
            .map(|path| cwd.join(path))
            .unwrap_or_else(default_system_settings);
        let defaults = env
            .get(OsStr::new("QWEN_CODE_SYSTEM_DEFAULTS_PATH"))
            .filter(|path| !path.is_empty())
            .map(|path| cwd.join(path))
            .unwrap_or_else(|| system.with_file_name("system-defaults.json"));
        Self {
            system,
            defaults,
            workspace: cwd.join(".qwen/settings.json"),
            user: global.join("settings.json"),
        }
    }

    /// Highest precedence first: system overrides, workspace, user, system defaults (qw-src
    /// `settings.ts` `mergeSettings`).
    fn layers(&self) -> [Option<Value>; 4] {
        [
            load(&self.system),
            load(&self.workspace),
            load(&self.user),
            load(&self.defaults),
        ]
    }
}

/// Whether a layer of this launch's settings already names the language of the output: the
/// person's choice stands. ADE's defaults file starts as a copy of theirs and is not written yet.
pub(super) fn sets_output_language(plan: &LaunchPlan, owner_home: &Path) -> bool {
    let account_home = plan
        .spec
        .env
        .get(OsStr::new("QWEN_HOME"))
        .map(PathBuf::from);
    let global = global_dir(owner_home, account_home.as_deref());
    Sources::new(&plan.spec.env, &plan.spec.cwd, &global)
        .layers()
        .iter()
        .flatten()
        .chain(&plan.settings)
        .any(|settings| !settings["general"]["outputLanguage"].is_null())
}

pub(super) fn set_output_language(settings: &mut Map<String, Value>, name: &str) {
    object(settings, "general").insert("outputLanguage".into(), name.into());
}

pub(crate) fn billing_settings(env: &Environment, cwd: &Path, home: &Path) -> [PathBuf; 4] {
    let sources = Sources::new(env, cwd, home);
    [
        sources.system,
        sources.workspace,
        sources.user,
        sources.defaults,
    ]
}

/// `QWEN_HOME`, else `~/.qwen` (qw-src `storage.ts` `getGlobalQwenDir`); the account's home
/// is what ADE sets `QWEN_HOME` to.
fn global_dir(owner_home: &Path, account_home: Option<&Path>) -> PathBuf {
    account_home.map_or_else(|| owner_home.join(".qwen"), Path::to_path_buf)
}

/// The directory that holds `projects/`: `QWEN_RUNTIME_DIR`, else `advanced.runtimeOutputDir` of
/// the merged settings, else the global directory (qw-src `storage.ts` `getRuntimeBaseDir`,
/// `config.ts` `setRuntimeBaseDir`). `~` and relative values resolve as Qwen does, and
/// `$NAME`, `${NAME}` and `${NAME:-default}` in a setting are expanded from the launch
/// environment.
pub(crate) fn runtime_dir(
    env: &Environment,
    cwd: &Path,
    owner_home: &Path,
    account_home: Option<&Path>,
) -> PathBuf {
    let global = global_dir(owner_home, account_home);
    let named = env
        .get(OsStr::new("QWEN_RUNTIME_DIR"))
        .and_then(OsStr::to_str)
        .filter(|dir| !dir.is_empty())
        .map(str::to_owned);
    let chosen = named.or_else(|| {
        Sources::new(env, cwd, &global)
            .layers()
            .into_iter()
            .flatten()
            .find_map(|settings| {
                settings["advanced"]["runtimeOutputDir"]
                    .as_str()
                    .filter(|dir| !dir.is_empty())
                    .map(|dir| expand_variables(dir, env))
            })
    });
    chosen.map_or(global, |dir| resolve_path(&dir, cwd, owner_home))
}

/// qw-src `storage.ts` `resolvePath`: `~`, `~/x` and `~\x` are the home directory; a relative
/// path is taken from the working directory; the result is normalised.
fn resolve_path(dir: &str, cwd: &Path, owner_home: &Path) -> PathBuf {
    let path = match dir {
        "~" => owner_home.to_path_buf(),
        _ => match dir.strip_prefix("~/").or_else(|| dir.strip_prefix("~\\")) {
            Some(rest) => rest
                .split(['/', '\\'])
                .filter(|part| !part.is_empty())
                .fold(owner_home.to_path_buf(), |path, part| path.join(part)),
            None => PathBuf::from(dir),
        },
    };
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    path.components().fold(PathBuf::new(), |mut path, part| {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                path.pop();
            }
            other => path.push(other),
        }
        path
    })
}

/// qw-src `envVarResolver.ts` `resolveEnvVarsInString`: `$NAME`, `${NAME}` and
/// `${NAME:-default}`; a name that is not set and has no default stays as written.
fn expand_variables(value: &str, env: &Environment) -> String {
    let lookup = |name: &str| {
        env.get(OsStr::new(name))
            .and_then(OsStr::to_str)
            .map(str::to_owned)
    };
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let (text, used) = if let Some(braced) = tail.strip_prefix('{') {
            match braced.find('}').filter(|end| *end > 0) {
                Some(end) => {
                    let inner = &braced[..end];
                    let (name, default) = match inner.split_once(":-") {
                        Some((name, default)) => (name, Some(default)),
                        None => (inner, None),
                    };
                    let text = lookup(name)
                        .or_else(|| default.map(str::to_owned))
                        .unwrap_or_else(|| format!("${{{inner}}}"));
                    (text, end + 2)
                }
                None => ("$".to_owned(), 0),
            }
        } else {
            let length = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(tail.len());
            if length == 0 {
                ("$".to_owned(), 0)
            } else {
                let name = &tail[..length];
                (lookup(name).unwrap_or_else(|| format!("${name}")), length)
            }
        };
        out.push_str(&text);
        rest = &tail[used..];
    }
    out.push_str(rest);
    out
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
    pub(super) fn qwen_hook(
        &mut self,
        event: Option<&str>,
        report: &ReportArgs,
        at: i64,
        account_success: Option<i64>,
    ) {
        use AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};
        let body = &report.payload;
        let prompt = || {
            body.get("prompt_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        // Any report but a notification is activity after the limit: the session is not idle there
        // (accounts.md 5.2). A failure that proves a 402 takes the mark again below.
        if event != Some("Notification") {
            self.end_quiet();
        }
        let state = match event {
            Some("UserPromptSubmit") => {
                // The old failure's 402 can have reached the file since its hook.
                self.success_prompt = None;
                self.read_pending_evidence(at, true, account_success);
                self.binding.last_error = None;
                self.clears_limit();
                self.quota_prompt = None;
                Running
            }
            Some("PermissionRequest") => WaitingApproval,
            Some("PostToolUse" | "PostToolUseFailure") if self.binding.state == WaitingApproval => {
                Running
            }
            Some("Stop") => {
                self.turn.ended_by_client(
                    at,
                    TurnOutcome::Done,
                    None,
                    named_work(body, at),
                    self.binding.limit.is_some() || self.binding.state == AtLimit,
                );
                self.quota_prompt = None;
                // The turn succeeded when the session file says its last request did.
                self.success_prompt = prompt();
                self.resolve_evidence(at);
                WaitingInput
            }
            Some("StopFailure") => {
                self.failed_turn = prompt().map(|prompt| FailedTurn {
                    at,
                    evidence: Evidence::Qwen { prompt },
                });
                let error = body.get("error").and_then(Value::as_str);
                if body.get("error_details").and_then(Value::as_str) == Some(SIGN_IN_REQUIRED) {
                    self.effects.push((Effect::SignInExpired, at));
                    self.binding.last_error = Some("authentication_failed".into());
                } else {
                    self.binding.last_error = error.map(str::to_owned);
                    if error == Some("billing_error") {
                        self.quota_prompt = prompt();
                        self.note_limit_input();
                    }
                }
                let code = self.binding.last_error.clone();
                let outcome = match code.as_deref() {
                    Some("authentication_failed") => TurnOutcome::SignedOut,
                    _ => TurnOutcome::Failed,
                };
                self.turn
                    .ended(at, outcome, code.as_deref(), Named::default());
                self.resolve_evidence(at);
                if self.binding.state == AtLimit {
                    return;
                }
                WaitingInput
            }
            Some("Notification") => {
                // The owner signed in again in the running session (qw-src `config.ts`
                // `refreshAuth`: `NotificationType.AuthSuccess`).
                if body.get("notification_type").and_then(Value::as_str) == Some("auth_success") {
                    self.effects.push((Effect::SignedIn, at));
                }
                self.resolve_evidence(at);
                return;
            }
            _ => {
                if matches!(event, Some("PostToolUse" | "PostToolUseFailure")) {
                    self.turn.began();
                }
                // The next report after a `billing_error` is another chance to find the record.
                self.resolve_evidence(at);
                return;
            }
        };
        self.state(state, at);
    }

    /// Reads what the session file says of the prompts the hooks left open (adapters.md 6.4):
    ///
    /// - A `billing_error` is a limit only when the prompt's `qwen-code.api_error` has status
    ///   402 (403 and "billing" in a message give the same hook error). Only the subscription's
    ///   quota error is the account's quota (`Effect::QuotaExhausted`); another provider's 402
    ///   is the role's limit alone.
    /// - A `Stop` is a successful turn when the prompt has a `qwen-code.api_response` with
    ///   status 200 (`Effect::TurnSucceeded`).
    fn resolve_evidence(&mut self, at: i64) {
        self.read_pending_evidence(at, false, None);
    }

    fn read_pending_evidence(&mut self, at: i64, next_prompt: bool, account_success: Option<i64>) {
        if self.quota_prompt.is_none() && self.success_prompt.is_none() {
            return;
        }
        if self.binding.client != AccountClient::QwenCode
            || self.binding.session.verification != AdapterVerification::Verified
        {
            return;
        }
        let Ok(Some(transcript)) = self.transcript() else {
            return;
        };
        if let Some(prompt) = self.quota_prompt.clone() {
            let evidence = prompt_evidence(&transcript.path, &prompt);
            if !self.profile.current() {
                return;
            }
            match evidence.error {
                Some(error) if error.status == PAYMENT_REQUIRED => {
                    self.quota_prompt = None;
                    let subscription = error.is_subscription_quota();
                    if next_prompt {
                        let refusal_at = error.at.or_else(|| {
                            let failure = self.failed_turn.as_ref()?;
                            matches!(&failure.evidence, Evidence::Qwen { prompt: failed } if *failed == prompt)
                                .then_some(failure.at)
                        });
                        let bound = self
                            .binding
                            .session
                            .bound_at
                            .as_ref()
                            .and_then(|at| at.as_deref())
                            .and_then(parse_limit_timestamp);
                        if subscription
                            && let Some(since) = refusal_at
                            && bound.is_some_and(|bound| since >= bound)
                            && since <= at
                            && at.saturating_sub(since)
                                <= crate::store::undated_stop_ms(AccountClient::QwenCode)
                            && account_success.is_none_or(|done| done <= since)
                            && self.left_limit().is_none_or(|left| left.since <= since)
                        {
                            self.remember_left_limit(since);
                            self.effects.push((Effect::QuotaExhausted, since));
                        }
                        return;
                    }
                    // The mark of this very failure, when nothing came after it.
                    self.limit_input = self.quota_mark.take();
                    self.binding.limit = Some(AdapterLimit {
                        kind: if subscription {
                            AdapterLimitKind::UsageLimit
                        } else {
                            AdapterLimitKind::CreditsDepleted
                        },
                        resets_at: None,
                        source: AdapterLimitSource::SessionFile,
                    });
                    self.state(AdapterState::AtLimit, at);
                    if subscription {
                        self.effects.push((Effect::QuotaExhausted, at));
                    }
                }
                Some(_) => {
                    self.quota_prompt = None;
                    self.quota_mark = None;
                }
                None => {}
            }
        }
        if let Some(prompt) = self.success_prompt.clone()
            && self.profile.current()
            && let Some((auth, success_at)) =
                prompt_evidence(&transcript.path, &prompt).success_auth
            && self.profile.current()
        {
            self.success_prompt = None;
            // The reading and the sign-in mark are the subscription's: a turn of an API-key
            // provider run in the same session says nothing about either.
            if auth.as_deref() == Some(SUBSCRIPTION_AUTH) {
                let success_at = success_at.or(self.last_stop).unwrap_or(at).min(at);
                self.effects.push((Effect::TurnSucceeded, success_at));
            }
        }
    }

    pub(crate) fn take_timed_effects(&mut self) -> Vec<(Effect, i64)> {
        std::mem::take(&mut self.effects)
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        self.take_timed_effects()
            .into_iter()
            .map(|(effect, _)| effect)
            .collect()
    }
}

/// What a `Stop` of Qwen Code 0.31.0 names: subagents and scheduled jobs, never a shell command
/// in the background, so empty lists do not say that nothing goes on. The list keeps subagents
/// that have finished
/// (https://github.com/QwenLM/qwen-code/blob/v0.31.0/packages/core/src/hooks/hookEventHandler.ts).
fn named_work(body: &JsonObject, at: i64) -> Named {
    let list = |key: &str| {
        body.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    Named {
        tasks: list("background_tasks")
            .filter(|row| {
                !matches!(
                    row["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                )
            })
            .map(|row| OwnTask {
                id: row["id"].as_str().map(str::to_owned),
                kind: TaskKind::Subagent,
                since: at,
                listens: false,
                awaits_more: false,
            })
            .collect(),
        wake_ups: list("crons")
            .filter(|row| row["enabled"] != false)
            .map(|row| WakeUp {
                at: row["next_run"].as_str().and_then(parse_limit_timestamp),
            })
            .collect(),
        whole: false,
    }
}

/// The API error of a prompt, as the session file's `qwen-code.api_error` event holds it.
struct ApiError {
    at: Option<i64>,
    status: u64,
    auth_type: Option<String>,
    message: Option<String>,
    model: Option<String>,
}

impl ApiError {
    /// The vendor's handler turns a 402 into the subscription quota error only for the
    /// `qwen-subscription` auth type with `code: "insufficient_quota"` in the body, and then
    /// replaces the message with the formatted credits text (qw-src `errorHandler.ts`,
    /// `subscription-quota.ts`). The code itself is not kept in the event, so that text is the
    /// evidence of it.
    fn is_subscription_quota(&self) -> bool {
        self.status == PAYMENT_REQUIRED
            && self.auth_type.as_deref() == Some(SUBSCRIPTION_AUTH)
            && self
                .message
                .as_deref()
                .is_some_and(|message| message.starts_with(SUBSCRIPTION_QUOTA_TEXT))
    }
}

#[derive(Default)]
struct PromptEvidence {
    error: Option<ApiError>,
    /// The auth type and time of the last `api_response` with status 200 that no error of
    /// the prompt followed.
    success_auth: Option<(Option<String>, Option<i64>)>,
}

/// What the file's tail holds of `prompt`: the last `qwen-code.api_error`, and whether a
/// `qwen-code.api_response` with status 200 came after no error of it, and its auth type.
fn prompt_evidence(path: &Path, prompt: &str) -> PromptEvidence {
    let mut evidence = PromptEvidence::default();
    let Ok(mut file) = File::open(path) else {
        return evidence;
    };
    let Ok(length) = file.metadata().map(|meta| meta.len()) else {
        return evidence;
    };
    let start = length.saturating_sub(TAIL_BYTES);
    let mut tail = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file.take(TAIL_BYTES).read_to_end(&mut tail).is_err()
    {
        return evidence;
    }
    for line in String::from_utf8_lossy(&tail)
        .lines()
        // A tail that starts inside a line has a partial first line.
        .skip(usize::from(start > 0))
    {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row["type"] != "system" || row["subtype"] != "ui_telemetry" {
            continue;
        }
        let event = &row["systemPayload"]["uiEvent"];
        if event["prompt_id"] != prompt {
            continue;
        }
        let at = event["event.timestamp"]
            .as_str()
            .and_then(parse_limit_timestamp)
            .or_else(|| row["timestamp"].as_str().and_then(parse_limit_timestamp));
        match event["event.name"].as_str() {
            Some("qwen-code.api_error") => {
                evidence.error = event["status_code"].as_u64().map(|status| ApiError {
                    at,
                    status,
                    auth_type: event["auth_type"].as_str().map(str::to_owned),
                    message: event["error_message"].as_str().map(str::to_owned),
                    model: event["model"].as_str().map(str::to_owned),
                });
                evidence.success_auth = None;
            }
            Some("qwen-code.api_response") if event["status_code"].as_u64() == Some(200) => {
                evidence.success_auth = Some((event["auth_type"].as_str().map(str::to_owned), at));
            }
            _ => {}
        }
    }
    evidence
}

/// The model that had no capacity for the failed prompt, `Some(None)` when its last error is
/// another one, and `None` while the file has no error of it. A turn of an API-key provider run
/// in the same session says nothing about the subscription's model.
pub(super) fn overloaded(path: &Path, prompt: &str) -> Option<Option<String>> {
    let evidence = prompt_evidence(path, prompt);
    let error = evidence.error?;
    let refused = error.status == OVERLOADED
        && error.auth_type.as_deref() == Some(SUBSCRIPTION_AUTH)
        && evidence.success_auth.is_none();
    Some(error.model.filter(|_| refused))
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
    // The converter leaves the prompt and candidate counts out when the provider reports only a
    // total (qw-src `converter.ts`). Such a record has no input or output to book, and the
    // total alone is not output: it is not counted (adapters.md 7).
    let absent = |key: &str| usage.get(key).is_none_or(Value::is_null);
    if absent("promptTokenCount") && absent("candidatesTokenCount") {
        return Ok(None);
    }
    let (prompt, cached) = (
        count("promptTokenCount")?,
        count("cachedContentTokenCount")?,
    );
    let (candidates, thoughts, total) = (
        count("candidatesTokenCount")?,
        count("thoughtsTokenCount")?,
        count("totalTokenCount")?,
    );
    // qw-src `gen-ai-usage.ts` `outputTokenCount`: a total inside the band that both
    // conventions allow decides; otherwise the provider's convention does. Every auth type but
    // Gemini, Vertex and Anthropic counts the reasoning inside the candidates, and the record
    // does not say which one ran, so the candidates stand.
    let output = match total.checked_sub(prompt) {
        Some(derived) if total > 0 && derived >= candidates && derived <= candidates + thoughts => {
            derived
        }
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
        at: millis,
        tokens: AdapterTokens {
            input_tokens: prompt.saturating_sub(cached),
            cache_read_tokens: cached,
            cache_write_tokens: 0,
            output_tokens: output,
            reasoning_tokens: usage.get("thoughtsTokenCount").map(|_| thoughts),
        },
    }))
}

#[cfg(test)]
mod tests {
    use ade_platform::Environment;
    use serde_json::json;

    use super::*;
    use crate::{
        claude::LaunchAccount,
        wire::accounts::{AccountKind, ResolvedBy},
    };

    fn set(env: &mut Environment, name: &str, value: &str) {
        env.set(name, value);
    }

    #[test]
    fn comments_and_a_byte_order_mark_are_read_as_qwen_reads_them() {
        let text =
            "\u{feff}{ // line\n \"a\": \"x // y /* z */\", /* block\n */ \"b\": [1, 2] } // end";
        let value: Value = serde_json::from_str(&strip_comments(text)).unwrap();
        assert_eq!(value, json!({"a": "x // y /* z */", "b": [1, 2]}));
        // An escaped quote does not end a string, so a comment mark after it stays inside.
        let value: Value =
            serde_json::from_str(&strip_comments(r#"{"a": "q\" // not", "b": 1}"#)).unwrap();
        assert_eq!(value, json!({"a": "q\" // not", "b": 1}));
        // An unfinished block comment runs to the end, as in the vendor's parser.
        assert_eq!(strip_comments("{} /* open").trim(), "{}");
    }

    #[test]
    fn variables_are_expanded_as_the_vendors_resolver_does() {
        let mut env = Environment::new();
        set(&mut env, "ROOT", "/data");
        assert_eq!(expand_variables("$ROOT/a", &env), "/data/a");
        assert_eq!(expand_variables("${ROOT}/a", &env), "/data/a");
        assert_eq!(expand_variables("${NONE:-/tmp}/a", &env), "/tmp/a");
        assert_eq!(expand_variables("${ROOT:-/tmp}/a", &env), "/data/a");
        // A name that is not set and has no default stays as written.
        assert_eq!(expand_variables("$NONE/a", &env), "$NONE/a");
        assert_eq!(expand_variables("${NONE}/a", &env), "${NONE}/a");
        assert_eq!(expand_variables("cost $ 5 $", &env), "cost $ 5 $");
    }

    /// `path`, written with a root and no drive, as Node's `path.resolve` reads it from `cwd`: on
    /// Windows it keeps the drive of `cwd`; elsewhere it is the path as written.
    fn rooted(cwd: &Path, path: &str) -> PathBuf {
        let mut rooted: PathBuf = cwd
            .components()
            .take_while(|part| matches!(part, std::path::Component::Prefix(_)))
            .collect();
        rooted.push(path);
        rooted
    }

    /// Adapter review B3: the order of qw-src `getRuntimeBaseDir` and `setRuntimeBaseDir`.
    #[test]
    fn the_runtime_directory_follows_the_environment_then_the_settings_then_the_home() {
        let root = tempfile::tempdir().unwrap();
        let (owner, cwd) = (root.path().join("owner"), root.path().join("work"));
        let account = root.path().join("account");
        fs::create_dir_all(&account).unwrap();
        fs::create_dir_all(cwd.join(".qwen")).unwrap();
        let system = root.path().join("system.json");
        let defaults = root.path().join("defaults.json");
        let mut env = Environment::new();
        env.set("QWEN_CODE_SYSTEM_SETTINGS_PATH", system.as_os_str());
        env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", defaults.as_os_str());
        let dir = |env: &Environment, home: Option<&Path>| runtime_dir(env, &cwd, &owner, home);
        let setting = |path: &Path, value: &str| {
            fs::write(
                path,
                json!({"advanced": {"runtimeOutputDir": value}}).to_string(),
            )
            .unwrap();
        };

        // No setting: the global directory, which is the account's home when it has one.
        assert_eq!(dir(&env, None), owner.join(".qwen"));
        assert_eq!(dir(&env, Some(&account)), account);

        // The settings, lowest layer first: system defaults, user, workspace, system. A value
        // with a root and no drive resolves as Node's `path.resolve` does: on Windows it takes
        // the drive of the working directory, so the expected path keeps the drive of `cwd`.
        setting(&defaults, "/from/defaults");
        assert_eq!(dir(&env, Some(&account)), rooted(&cwd, "/from/defaults"));
        setting(&account.join("settings.json"), "/from/user");
        assert_eq!(dir(&env, Some(&account)), rooted(&cwd, "/from/user"));
        setting(&cwd.join(".qwen/settings.json"), "/from/workspace");
        assert_eq!(dir(&env, Some(&account)), rooted(&cwd, "/from/workspace"));
        setting(&system, "/from/system");
        assert_eq!(dir(&env, Some(&account)), rooted(&cwd, "/from/system"));

        // The environment outranks every setting; an empty value is no value.
        set(&mut env, "QWEN_RUNTIME_DIR", "/from/environment");
        assert_eq!(dir(&env, Some(&account)), rooted(&cwd, "/from/environment"));
        set(&mut env, "QWEN_RUNTIME_DIR", "");
        assert_eq!(dir(&env, Some(&account)), rooted(&cwd, "/from/system"));
    }

    #[test]
    fn a_relative_or_home_runtime_directory_resolves_as_qwen_resolves_it() {
        let root = tempfile::tempdir().unwrap();
        let (owner, cwd) = (root.path().join("owner"), root.path().join("work"));
        let mut env = Environment::new();
        let mut dir = |value: &str| {
            set(&mut env, "QWEN_RUNTIME_DIR", value);
            runtime_dir(&env, &cwd, &owner, None)
        };
        assert_eq!(dir("rel/dir"), cwd.join("rel/dir"));
        assert_eq!(dir("./a/../b"), cwd.join("b"));
        assert_eq!(dir("~"), owner);
        assert_eq!(dir("~/runtime"), owner.join("runtime"));
        assert_eq!(dir("~\\runtime"), owner.join("runtime"));
        // A root without a drive takes the working directory's drive on Windows, as Node's
        // `path.resolve` does; elsewhere the path stays as written.
        assert_eq!(dir("/abs/./x/../y"), rooted(&cwd, "/abs/y"));

        // A setting may use the launch environment.
        let account = root.path().join("account");
        fs::create_dir_all(&account).unwrap();
        fs::write(
            account.join("settings.json"),
            r#"{"advanced": {"runtimeOutputDir": "${DATA}/qwen"}}"#,
        )
        .unwrap();
        let mut env = Environment::new();
        set(&mut env, "DATA", "/mnt/data");
        env.set(
            "QWEN_CODE_SYSTEM_SETTINGS_PATH",
            root.path().join("none.json").as_os_str(),
        );
        assert_eq!(
            runtime_dir(&env, &cwd, &owner, Some(&account)),
            rooted(&cwd, "/mnt/data/qwen")
        );
    }

    /// Adapter review B3: the generation keeps the directory the launch resolved.
    #[test]
    fn a_launch_keeps_the_resolved_runtime_directory_for_the_session_lookups() {
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("runtime");
        let mut env = Environment::new();
        env.set("QWEN_RUNTIME_DIR", runtime.as_os_str());
        let account = LaunchAccount {
            account_id: "account".into(),
            resolved_by: ResolvedBy::ClientDefault,
            kind: AccountKind::Subscription,
            program: root.path().join("qwen"),
            home: None,
            client_version: Some("0.29.9".into()),
        };
        let plan = launch(
            LaunchRequest {
                terminal_id: "terminal",
                role_id: "role",
                generation: 1,
                cwd: root.path(),
                owner_home: root.path(),
                account: &account,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: Path::new("/forwarder"),
                generation_dir: &root.path().join("generation"),
            },
            env,
            0,
        )
        .unwrap();
        assert_eq!(plan.generation.home, runtime);
    }
}
