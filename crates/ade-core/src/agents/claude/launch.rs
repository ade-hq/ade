use std::{
    cell::RefCell,
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use ade_platform::{
    Environment, ExitStatus, HostOs, LaunchSpec, PipedStdio, Platform, Signal, Stage, hook_entry,
    host_os,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Generation, status_line::first_choice};

mod versions;
use crate::{
    accounts::{agy_usage::LaunchVersion, gate::Gates},
    agents::{checkout::main_checkout, refused::Refused},
    ipc::{error, internal},
    supervisor::{Service, timestamp},
    wire::{
        accounts::{AccountKind, HomeLocation, ResolveArgs, ResolvedBy},
        agents::{
            AccountClient, AdapterBinding, AdapterNote, AdapterSession, AdapterSessionMode,
            AdapterState, AdapterVerification,
        },
        common::{Error, ErrorCode},
    },
};

pub(crate) use versions::LaunchVersions;

pub const MIN_VERSION: (u32, u32, u32) = (2, 1, 234);

#[derive(Clone, Copy)]
pub(crate) enum LaunchRead<'a> {
    Limits(&'a str),
    NamedAntigravity {
        account: &'a str,
        version: Option<&'a LaunchVersion>,
    },
    Handover {
        account: &'a str,
        program: &'a HandoverProgram,
        limits_read: bool,
    },
}

impl LaunchRead<'_> {
    fn account(&self) -> &str {
        match self {
            Self::Limits(account)
            | Self::NamedAntigravity { account, .. }
            | Self::Handover { account, .. } => account,
        }
    }

    fn limits_account(&self) -> Option<&str> {
        match self {
            Self::Handover {
                limits_read: false, ..
            } => None,
            _ => Some(self.account()),
        }
    }
}

/// The launcher's observed version is valid only for the program checked before the handover.
pub(crate) struct HandoverProgram {
    program: PathBuf,
    file: ade_platform::FileId,
    revision: fs::Metadata,
    version: Option<String>,
}

type VersionFiles = Vec<(PathBuf, Option<HandoverProgram>)>;

thread_local! {
    // Scoped to one successor plan. A version answer cannot outlive the file it came from.
    static HANDOVER_VERSION: RefCell<Option<VersionFiles>> = const { RefCell::new(None) };
}

impl HandoverProgram {
    pub(crate) fn observe<T>(
        plan: impl FnOnce() -> T,
    ) -> (T, impl FnOnce(&Platform, &LaunchPlan) -> Option<Self>) {
        struct Restore(Option<VersionFiles>);
        impl Drop for Restore {
            fn drop(&mut self) {
                HANDOVER_VERSION.replace(self.0.take());
            }
        }

        let restore = Restore(HANDOVER_VERSION.replace(Some(Vec::new())));
        let result = plan();
        let observed = HANDOVER_VERSION.take().unwrap_or_default();
        drop(restore);
        (result, move |platform, plan| {
            let path = &plan.spec.program;
            let mut proof = match observed.into_iter().rev().find(|(asked, _)| asked == path) {
                Some((_, proof)) => proof?,
                None => Self::capture(platform, path.clone())?,
            };
            if let Some(version) = &plan.generation.client_version {
                proof.version = Some(version.clone());
            }
            proof.matches(platform, path).then_some(proof)
        })
    }

    fn capture(platform: &Platform, program: PathBuf) -> Option<Self> {
        Some(Self {
            file: platform.paths.file_id(&program).ok()?,
            revision: fs::metadata(&program).ok()?,
            program,
            version: None,
        })
    }

    pub(crate) fn matches(&self, platform: &Platform, program: &Path) -> bool {
        platform.paths.file_id(program).ok().as_ref() == Some(&self.file)
            && fs::metadata(program)
                .is_ok_and(|current| ade_platform::same_file_revision(&current, &self.revision))
    }

    pub(crate) fn unchanged(&self, platform: &Platform) -> bool {
        self.matches(platform, &self.program)
    }

    fn use_program(
        &self,
        platform: &Platform,
        program: PathBuf,
    ) -> Result<(PathBuf, Option<String>), Error<ErrorCode>> {
        if !self.matches(platform, &program) {
            return Err(handover_program_changed());
        }
        Ok((program, self.version.clone()))
    }
}

fn handover_program_changed() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The replacement's program changed while the handover was being prepared",
        true,
        json!({"reason": "handover_program_changed"}),
    )
}

const SETTINGS_FILE: &str = "claude-settings.json";
const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Stop",
    "StopFailure",
    "Notification",
    "SessionEnd",
];
/// The first version with the `Interrupt` hook. An older one stops at a warning dialog for the
/// name, before the session starts, so an unattended start would hang there.
const INTERRUPT_VERSION: (u32, u32, u32) = (2, 1, 335);

pub struct LaunchAccount {
    pub account_id: String,
    pub resolved_by: ResolvedBy,
    pub kind: AccountKind,
    pub program: PathBuf,
    /// `None` selects the documented client default.
    pub home: Option<PathBuf>,
    pub client_version: Option<String>,
}

/// The home a launch on this account names: `None` for the client's default
/// home, the account's canonical folder otherwise. A resume looks for the
/// saved transcript there, and so does the takeback of an outside session.
pub(crate) fn launch_home(
    account: &crate::wire::accounts::Account,
) -> Result<Option<PathBuf>, Error<ErrorCode>> {
    if account.home.location == HomeLocation::ClientDefault {
        return Ok(None);
    }
    Ok(Some(PathBuf::from(
        account.home.canonical_path.clone().ok_or_else(internal)?,
    )))
}

impl LaunchAccount {
    pub(crate) fn resolve(
        service: &Service,
        args: &ResolveArgs,
        cwd: &Path,
        env: &Environment,
        gates: Gates,
        managed: bool,
        read: Option<LaunchRead<'_>>,
    ) -> Result<Self, Error<ErrorCode>> {
        Self::select(service, args, gates, managed, read)?.program(service, cwd, env, read, None)
    }

    pub(crate) fn select(
        service: &Service,
        args: &ResolveArgs,
        gates: Gates,
        managed: bool,
        read: Option<LaunchRead<'_>>,
    ) -> Result<LaunchSelection, Error<ErrorCode>> {
        let resolution = service
            .resolve_account_after_read(
                args,
                gates,
                managed,
                read.as_ref().and_then(LaunchRead::limits_account),
            )
            .map_err(|failure| {
                if failure.code == ErrorCode::AccountUnusable
                    && failure.details.get("reason").and_then(Value::as_str)
                        == Some("client_not_installed")
                {
                    return client_not_installed(args.client);
                }
                failure
            })?;
        if matches!(read, Some(LaunchRead::Handover { account, .. }) if account != resolution.account.id.as_str())
        {
            return Err(handover_program_changed());
        }
        Ok(LaunchSelection {
            home: launch_home(&resolution.account)?,
            account_id: resolution.binding.account_id,
            resolved_by: resolution.binding.resolved_by,
            kind: resolution.account.kind,
            client: args.client,
            managed,
        })
    }

    fn program(
        service: &Service,
        client: AccountClient,
        cwd: &Path,
        env: &Environment,
        probe: bool,
    ) -> Result<(PathBuf, Option<String>), Error<ErrorCode>> {
        let program = Self::program_path(service, client, env)?;
        let version = probe
            .then(|| detect_client_version(&service.platform, client, &program, cwd, env))
            .flatten();
        Ok((program, version))
    }

    fn program_path(
        service: &Service,
        client: AccountClient,
        env: &Environment,
    ) -> Result<PathBuf, Error<ErrorCode>> {
        let preferred = (client == AccountClient::Codex)
            .then(|| service.preferred_codex_launcher())
            .flatten();
        preferred
            .map_or_else(
                || crate::clients::start::find(&service.platform, client, env),
                Ok,
            )
            .map_err(|_| client_not_installed(client))
    }

    /// An owner can continue a default-home session before registering that home.
    pub(crate) fn unregistered(
        service: &Service,
        client: AccountClient,
        cwd: &Path,
        env: &Environment,
        managed: bool,
    ) -> Result<Self, Error<ErrorCode>> {
        let (program, client_version) = if managed {
            super::managed_package::launch_program(service, cwd, env)?
        } else {
            Self::program(service, client, cwd, env, true)?
        };
        Ok(Self {
            account_id: String::new(),
            resolved_by: ResolvedBy::ClientDefault,
            kind: AccountKind::Subscription,
            program,
            home: None,
            client_version,
        })
    }

    pub(crate) fn qualified_opencode(
        platform: &Platform,
        cwd: &Path,
        scoped: &Environment,
    ) -> Result<(PathBuf, String), Error<ErrorCode>> {
        Self::qualified_opencode_with(platform, scoped, |program, env| {
            detect_client_version(platform, AccountClient::OpenCode2, program, cwd, env)
        })
    }

    fn qualified_opencode_with(
        platform: &Platform,
        scoped: &Environment,
        mut version: impl FnMut(&Path, &Environment) -> Option<String>,
    ) -> Result<(PathBuf, String), Error<ErrorCode>> {
        [AccountClient::OpenCode2.program(), "opencode"]
            .into_iter()
            .find_map(|name| {
                let program = platform
                    .shells
                    .resolve_program(OsStr::new(name), scoped)
                    .ok()?;
                let version = version(&program, scoped)?;
                let version = crate::agents::opencode::version_in(&version);
                crate::agents::opencode::pinned(version).then(|| (program, version.to_owned()))
            })
            .ok_or_else(|| client_not_installed(AccountClient::OpenCode2))
    }
}

pub(crate) struct LaunchSelection {
    account_id: String,
    resolved_by: ResolvedBy,
    kind: AccountKind,
    home: Option<PathBuf>,
    client: AccountClient,
    managed: bool,
}

impl LaunchSelection {
    pub(crate) fn program(
        &self,
        service: &Service,
        cwd: &Path,
        env: &Environment,
        read: Option<LaunchRead<'_>>,
        mut versions: Option<&mut LaunchVersions>,
    ) -> Result<LaunchAccount, Error<ErrorCode>> {
        let platform = &service.platform;
        let version = |versions: Option<&mut LaunchVersions>, program: &Path, env: &Environment| {
            match versions {
                Some(versions) => versions.read(platform, program, cwd, env, self.client),
                None => detect_client_version(platform, self.client, program, cwd, env),
            }
        };
        let read = read.filter(|read| read.account() == self.account_id.as_str());
        let (program, client_version) = if let Some(LaunchRead::Handover { program, .. }) = read {
            let path = if self.managed {
                super::managed_package::launch_program_path(service)?
            } else if self.client == AccountClient::OpenCode2 {
                let home = self
                    .home
                    .as_deref()
                    .ok_or_else(|| client_not_installed(self.client))?;
                let scoped = crate::agents::opencode::isolated_environment(env.clone(), home);
                [AccountClient::OpenCode2.program(), "opencode"]
                    .into_iter()
                    .filter_map(|name| {
                        platform
                            .shells
                            .resolve_program(OsStr::new(name), &scoped)
                            .ok()
                    })
                    .find(|path| path == &program.program)
                    .ok_or_else(handover_program_changed)?
            } else {
                LaunchAccount::program_path(service, self.client, env)?
            };
            program.use_program(platform, path)?
        } else if self.managed {
            let program = super::managed_package::launch_program_path(service)?;
            let version = version(versions, &program, env);
            super::managed_package::check_launch_version(version.as_deref())?;
            (program, version)
        } else if self.client == AccountClient::OpenCode2 {
            let home = self
                .home
                .as_deref()
                .ok_or_else(|| client_not_installed(self.client))?;
            crate::agents::opencode::prepare_home(platform, home).map_err(|_| internal())?;
            let scoped = crate::agents::opencode::isolated_environment(env.clone(), home);
            let (program, version) =
                LaunchAccount::qualified_opencode_with(platform, &scoped, |program, scoped| {
                    version(versions.as_deref_mut(), program, scoped)
                })?;
            (program, Some(version))
        } else if let Some(LaunchRead::NamedAntigravity { version: proof, .. }) = read {
            let program = crate::clients::start::find(platform, self.client, env)
                .map_err(|_| client_not_installed(self.client))?;
            let version = match versions {
                Some(versions) => {
                    versions.carried(platform, &program, cwd, env, proof, self.client)
                }
                None => proof.and_then(|read| read.for_program(platform, &program)),
            };
            (program, version)
        } else {
            let program = LaunchAccount::program_path(service, self.client, env)?;
            let version = self
                .client
                .definition()
                .launch_version_probe
                .then(|| version(versions, &program, env))
                .flatten();
            (program, version)
        };
        Ok(LaunchAccount {
            account_id: self.account_id.clone(),
            resolved_by: self.resolved_by,
            kind: self.kind,
            program,
            home: self.home.clone(),
            client_version,
        })
    }
}

fn client_not_installed(client: AccountClient) -> Error<ErrorCode> {
    error(
        ErrorCode::ClientNotInstalled,
        match client {
            AccountClient::ClaudeCode => "Claude Code was not found",
            AccountClient::QwenCode => "Qwen Code was not found",
            AccountClient::Antigravity => "Antigravity was not found",
            AccountClient::OpenCode2 => "OpenCode 2 was not found",
            AccountClient::Codex => "Codex was not found",
        },
        false,
        json!({"client": client}),
    )
}

pub(super) fn detect_version(
    platform: &Platform,
    program: &Path,
    cwd: &Path,
    env: &Environment,
) -> Option<String> {
    detect_client_version(platform, AccountClient::ClaudeCode, program, cwd, env)
}

fn detect_client_version(
    platform: &Platform,
    client: AccountClient,
    program: &Path,
    cwd: &Path,
    env: &Environment,
) -> Option<String> {
    let mut proof = HANDOVER_VERSION.with_borrow(|observed| {
        observed
            .is_some()
            .then(|| HandoverProgram::capture(platform, program.to_owned()))
    });
    let spec = version_spec(program, cwd, env);
    let version = crate::clients::start::expand(platform, &spec)
        .ok()
        .and_then(|spec| read_version(platform, &spec, client));
    // Some adapters use the answer to build the launch but do not store it in the generation.
    if let Some(Some(proof)) = &mut proof {
        proof.version.clone_from(&version);
    }
    HANDOVER_VERSION.with_borrow_mut(|observed| {
        if let (Some(observed), Some(proof)) = (observed, proof) {
            observed.push((program.to_owned(), proof));
        }
    });
    version
}

fn version_spec(program: &Path, cwd: &Path, env: &Environment) -> LaunchSpec {
    LaunchSpec {
        program: program.to_owned(),
        args: vec!["--version".into()],
        cwd: cwd.to_owned(),
        env: env.clone(),
        tag: "role-client-version".into(),
        sandbox: None,
    }
}

fn read_version(platform: &Platform, spec: &LaunchSpec, client: AccountClient) -> Option<String> {
    const BOUND: Duration = Duration::from_secs(2);
    let remaining = || crate::accounts::handover_deadline::duration(client, BOUND);
    if remaining().is_zero() {
        return None;
    }
    let child = platform
        .processes
        .spawn_piped(
            spec,
            PipedStdio {
                stdin: false,
                stdout: true,
                stderr: false,
            },
        )
        .ok()?;
    let (send, receive) = mpsc::sync_channel(1);
    let stdout = child.stdout?;
    std::thread::spawn(move || {
        let mut text = String::new();
        if stdout.take(4096).read_to_string(&mut text).is_ok() {
            let _ = send.send(text);
        }
    });
    if !matches!(
        child.tree.wait(remaining()),
        Ok(Some(
            ExitStatus::UnixCode { code: 0 } | ExitStatus::WindowsCode { code: 0 }
        ))
    ) {
        let _ = child.tree.stop(Signal::Terminate, Duration::ZERO);
        return None;
    }
    let output = receive.recv_timeout(remaining()).ok();
    if output.is_none() {
        let _ = child.tree.stop(Signal::Terminate, Duration::ZERO);
    }
    output
}

pub struct LaunchRequest<'a> {
    pub terminal_id: &'a str,
    pub role_id: &'a str,
    pub generation: u64,
    pub cwd: &'a Path,
    pub owner_home: &'a Path,
    pub account: &'a LaunchAccount,
    /// A verified current binding for a resume, or `None` for a new session.
    pub resume: Option<&'a AdapterSession>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub prompt: Option<&'a str>,
    pub title: &'a str,
    pub forwarder: &'a Path,
    pub generation_dir: &'a Path,
}

pub struct LaunchPlan {
    pub spec: LaunchSpec,
    pub generation: Generation,
    pub settings: Option<Value>,
    /// More private files of the generation's directory (Antigravity CLI: the hooks plugin,
    /// adapters.md 4.5), by path relative to it.
    pub files: Vec<(PathBuf, Value)>,
    /// Private text files of the same directory (Antigravity CLI: the introduction's rule). One
    /// with an absolute path lies elsewhere (OpenCode 2: the rules that all launches of a tab
    /// share, adapters.md 2.2).
    pub texts: Vec<(PathBuf, String)>,
    pub recorded: Value,
    pub(crate) managed_prompt: Option<String>,
    pub(crate) antigravity_pin: Option<crate::accounts::billing_route::AntigravityPin>,
}

impl LaunchPlan {
    pub fn build(request: LaunchRequest<'_>, env: Environment, at: i64) -> io::Result<Self> {
        Self::build_for(request, env, at, None)
    }

    /// Record the exact OpenCode provider/model before saving a launch on an engine adehq
    /// started here or a server explicitly chosen by the person.
    pub fn record_local_model(&mut self, engine: &str, model: &str) -> io::Result<()> {
        if self.generation.binding.client != AccountClient::OpenCode2
            || engine.trim().is_empty()
            || engine.chars().any(char::is_control)
            || model.len() > 200
            || model.chars().any(char::is_control)
            || model
                .split_once('/')
                .is_none_or(|(provider, id)| provider.is_empty() || id.is_empty())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid local model launch",
            ));
        }
        self.recorded["local_model"] = json!({"engine": engine, "model": model});
        Ok(())
    }

    pub(crate) fn use_managed_dialogue(&mut self, prompt: Option<&str>) -> io::Result<()> {
        let recorded = self.recorded["args"]
            .as_array_mut()
            .ok_or_else(|| io::Error::other("missing Claude launch arguments"))?;
        if let Some(prompt) = prompt {
            if !self.spec.args.ends_with(&["--".into(), prompt.into()]) {
                return Err(io::Error::other("missing Claude launch prompt"));
            }
            self.spec.args.truncate(self.spec.args.len() - 2);
            recorded.truncate(self.spec.args.len());
            self.managed_prompt = Some(prompt.into());
        }
        for flag in crate::agents::managed::FLAGS {
            self.spec.args.push((*flag).into());
            recorded.push(json!(flag));
        }
        self.spec
            .env
            .set("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1");
        let names: Vec<_> = self
            .spec
            .env
            .names()
            .map(|name| name.to_string_lossy())
            .collect();
        self.recorded["env_names"] = json!(names);
        self.generation
            .binding
            .notes
            .push(AdapterNote::ManagedDialogue);
        Ok(())
    }

    pub(crate) fn build_replay(
        request: LaunchRequest<'_>,
        env: Environment,
        at: i64,
        scenario: &Path,
    ) -> io::Result<Self> {
        Self::build_for(request, env, at, Some(scenario))
    }

    fn build_for(
        request: LaunchRequest<'_>,
        mut env: Environment,
        at: i64,
        scenario: Option<&Path>,
    ) -> io::Result<Self> {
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
            title,
            forwarder,
            generation_dir,
        } = request;
        let (mode, option, id) = if let Some(session) = resume {
            let id = session
                .id
                .as_ref()
                .filter(|id| Uuid::parse_str(id).is_ok())
                .filter(|_| {
                    session.verification == AdapterVerification::Verified
                        && session.client == AccountClient::ClaudeCode
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Claude resume requires a verified session",
                    )
                })?;
            (AdapterSessionMode::Resume, "--resume", id.clone())
        } else {
            (AdapterSessionMode::New, "--session-id", random_uuid()?)
        };
        let home = account
            .home
            .clone()
            .unwrap_or_else(|| owner_home.join(".claude"));
        let user_settings = if scenario.is_some() {
            Vec::new()
        } else {
            owner_settings(&home, cwd, &env)
        };
        let managed = scenario.is_none().then(|| managed_settings(&env)).flatten();
        let disabled = managed.as_ref().is_some_and(|settings| {
            settings["allowManagedHooksOnly"] == true || settings["disableAllHooks"] == true
        }) || user_settings
            .iter()
            .find_map(|settings| settings["disableAllHooks"].as_bool())
            == Some(true);
        let supported = scenario.is_some()
            || account
                .client_version
                .as_deref()
                .is_some_and(supported_version);
        if resume.is_some() {
            if !supported {
                return Err(Refused::ClientTooOld.into());
            }
            if disabled {
                return Err(Refused::HooksDisabled.into());
            }
        }
        let mut args = vec![option.into(), id.clone(), "--name".into(), title.into()];
        if let Some(model) = model {
            args.extend(["--model".into(), model.into()]);
        }
        if let Some(effort) = effort {
            args.extend(["--effort".into(), effort.into()]);
            env.remove(OsStr::new("CLAUDE_CODE_EFFORT_LEVEL"));
        }
        if let Some(home) = &account.home {
            env.set("CLAUDE_CONFIG_DIR", home.as_os_str());
        } else {
            env.remove(OsStr::new("CLAUDE_CONFIG_DIR"));
        }
        if account.kind == AccountKind::Subscription {
            for name in [
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_API_KEY",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "ANTHROPIC_PROFILE",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
            ] {
                env.remove(OsStr::new(name));
            }
        }
        env.set("ADE_TERMINAL_ID", terminal_id);
        env.set("ADE_GENERATION", generation.to_string());
        env.set("ADE_ROLE_ID", role_id);
        env.remove(OsStr::new("ADE_CHAIN_STATUSLINE"));
        if let Some(scenario) = scenario {
            env.set("ADE_REPLAY_SCENARIO", scenario.as_os_str());
        }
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
            let owner_line = user_settings
                .iter()
                .find_map(|settings| settings.get("statusLine"));
            if let Some(command) = owner_line.and_then(|line| line["command"].as_str()) {
                env.set("ADE_CHAIN_STATUSLINE", command);
            }
            let settings_path = generation_dir.join(SETTINGS_FILE);
            args.extend(["--settings".into(), utf8(&settings_path)?.into()]);
            state = AdapterState::Starting;
            let mut settings = settings(host_os(), utf8(forwarder)?, owner_line);
            if account
                .client_version
                .as_deref()
                .is_some_and(|version| version_at_least(version, INTERRUPT_VERSION))
            {
                add_interrupt_hook(&mut settings, host_os(), utf8(forwarder)?);
            }
            Some(settings)
        };
        let mut recorded_args = args.clone();
        if let Some(prompt) = prompt {
            if prompt.len() > 64 * 1024 || prompt.contains('\0') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Claude prompt",
                ));
            }
            args.extend(["--".into(), prompt.into()]);
            recorded_args.extend(["--".into(), "<prompt>".into()]);
        }
        let names: Vec<_> = env.names().map(|name| name.to_string_lossy()).collect();
        let mut recorded = json!({
            "client": AccountClient::ClaudeCode, "program": account.program, "args": recorded_args,
            "adapter_version": AccountClient::ClaudeCode.definition().adapter.version(),
            "env_names": names, "model": model, "effort": effort, "session_mode": mode, "session_id": id,
        });
        if scenario.is_some() {
            recorded["sandbox"] = json!(true);
        } else {
            recorded["account_id"] = json!(account.account_id);
            recorded["resolved_by"] = json!(account.resolved_by);
        }
        Ok(Self {
            spec: LaunchSpec {
                program: account.program.clone(),
                args: args.into_iter().map(Into::into).collect(),
                cwd: cwd.into(),
                env,
                tag: format!("{terminal_id}:{generation}"),
                sandbox: None,
            },
            generation: Generation {
                binding: AdapterBinding {
                    role_id: role_id.into(),
                    client: AccountClient::ClaudeCode,
                    session_mode: mode,
                    model: model.map(str::to_owned),
                    effort: effort.map(str::to_owned),
                    session: AdapterSession {
                        client: AccountClient::ClaudeCode,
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
                },
                generation,
                failback_plan: None,
                removed_from_plan: false,
                stopped_by_person: false,
                brought_back: false,
                compaction_hooks: false,
                compaction_observed_at: None,
                compaction_reread: None,
                compaction_half: None,
                context_used_percent: None,
                home,
                profile: Default::default(),
                codex_scoped_hooks: false,
                codex_prompt_context_hook: false,
                client_version: account.client_version.clone(),
                confirmation: None,
                clear_transcript_path: None,
                quota_prompt: None,
                success_prompt: None,
                effects: Vec::new(),
                previous: resume.cloned(),
                usage_ends: Default::default(),
                usage_incomplete: false,
                leased_sessions: Default::default(),
                prompt_passed: prompt.is_some(),
                ended_unreported: false,
                reports_enabled: settings.is_some(),
                clear_pending: false,
                last_input: None,
                first_prompt_submit: None,
                last_prompt_submit: None,
                last_stop: None,
                before_notice: None,
                notice_limit: None,
                turn: Default::default(),
                overloads: Vec::new(),
                failed_turn: None,
                last_status: None,
                observed_model: None,
                quota_reset: None,
                limit_input: None,
                quota_mark: None,
                limit_stop: None,
                limit_refusal: None,
                turn_after_limit: None,
                over_before: None,
                cut: Default::default(),
                carried_limit: None,
                ended_in: None,
                continuation: None,
                session_model: None,
                model_before: None,
            },
            settings,
            files: Vec::new(),
            texts: Vec::new(),
            recorded,
            managed_prompt: None,
            antigravity_pin: None,
        })
    }

    /// The caller owns the generation directory's lifetime.
    /// Install the synchronous hooks in the existing launch overlay.
    pub fn install_compaction_hooks(&mut self, forwarder: &Path) -> io::Result<()> {
        if self.generation.binding.client != AccountClient::ClaudeCode {
            return Ok(());
        }
        let Some(settings) = &mut self.settings else {
            return Ok(());
        };
        add_compaction_hooks(settings, host_os(), utf8(forwarder)?);
        self.generation.compaction_hooks = true;
        Ok(())
    }

    pub fn write_settings(&self, platform: &Platform, dir: &Path) -> io::Result<()> {
        let file = match self.generation.binding.client {
            AccountClient::QwenCode => crate::agents::qwen::SETTINGS_FILE,
            AccountClient::Antigravity => crate::agents::antigravity::SETTINGS_FILE,
            AccountClient::OpenCode2 => {
                crate::agents::opencode::write_tool_plugin(platform, dir)?;
                crate::agents::opencode::SETTINGS
            }
            _ => SETTINGS_FILE,
        };
        for (path, content) in &self.files {
            crate::lan::records::save_json(platform.paths.as_ref(), &dir.join(path), content)
                .map_err(|_| io::Error::other("could not write the private agent hooks file"))?;
        }
        for (path, text) in &self.texts {
            crate::lan::records::write_private(
                platform.paths.as_ref(),
                &dir.join(path),
                text.as_bytes(),
            )
            .map_err(|_| io::Error::other("could not write the private agent rule file"))?;
        }
        if let Some(settings) = &self.settings {
            crate::lan::records::save_json(platform.paths.as_ref(), &dir.join(file), settings)
                .map_err(|_| io::Error::other("could not write the private agent settings file"))?;
        } else if self.generation.binding.client == AccountClient::Antigravity {
            platform.trace.emit(
                &self.spec.tag,
                None,
                Stage::Core("adapter.antigravity.unsupported_version"),
            );
        } else if self.generation.binding.client == AccountClient::QwenCode {
            let reason = if self
                .generation
                .binding
                .notes
                .contains(&AdapterNote::HooksDisabled)
            {
                "adapter.qwen.hooks_disabled"
            } else {
                "adapter.qwen.unsupported_version"
            };
            platform
                .trace
                .emit(&self.spec.tag, None, Stage::Core(reason));
        } else if self.generation.binding.client == AccountClient::ClaudeCode {
            let reason = if self
                .generation
                .binding
                .notes
                .contains(&AdapterNote::HooksDisabled)
            {
                "adapter.claude.hooks_disabled"
            } else {
                "adapter.claude.unsupported_version"
            };
            platform
                .trace
                .emit(&self.spec.tag, None, Stage::Core(reason));
        }
        Ok(())
    }
}

pub(crate) fn random_uuid() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| io::Error::other("could not generate a Claude session id"))?;
    Ok(uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string())
}

fn supported_version(value: &str) -> bool {
    version_at_least(value, MIN_VERSION)
}

/// The first word of the CLI's `--version` output is `major.minor.patch`.
pub(crate) fn version_at_least(value: &str, minimum: (u32, u32, u32)) -> bool {
    let Some(version) = value.split_whitespace().next() else {
        return false;
    };
    let mut parts = version.split('.').map(str::parse::<u32>);
    let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    (major, minor, patch) >= minimum
}

fn add_interrupt_hook(settings: &mut Value, os: HostOs, forwarder: &str) {
    let hook = hook_entry(os, forwarder, &["--ade-hook", "claude_hook", "Interrupt"]);
    settings["hooks"]["Interrupt"] = json!([{ "hooks": [hook] }]);
}

/// The synchronous compaction hooks, added to the launch overlay of `settings`.
fn add_compaction_hooks(settings: &mut Value, os: HostOs, forwarder: &str) {
    let hook = |event: &str| {
        hook_entry(
            os,
            forwarder,
            &["--ade-hook", "claude_hook", event, "compact"],
        )
    };
    settings["hooks"]["SessionStart"][0]["matcher"] = json!("startup|resume|clear");
    let compact_start = json!({"matcher": "compact", "hooks": [hook("SessionStart")]});
    if let Some(groups) = settings["hooks"]["SessionStart"].as_array_mut() {
        groups.push(compact_start);
    }
    settings["hooks"]["PreCompact"] =
        json!([{"matcher": "auto|manual", "hooks": [hook("PreCompact")]}]);
}

fn settings(os: HostOs, forwarder: &str, owner_line: Option<&Value>) -> Value {
    let hooks = EVENTS
        .iter()
        .map(|event| {
            let hook = hook_entry(os, forwarder, &["--ade-hook", "claude_hook", *event]);
            let mut group = json!({ "hooks": [hook] });
            // Process exits are settled by the PTY. These reasons switch sessions
            // within the same process and still need ordered reports.
            if *event == "SessionEnd" {
                group["matcher"] = json!("clear|resume|fork|background");
            }
            ((*event).into(), json!([group]))
        })
        .collect::<Map<_, _>>();
    // The first choice here; `choose_status_line` settles it at launch (status_line.rs).
    let command = first_choice(os, forwarder);
    let mut line = json!({ "type": "command", "command": command });
    for field in ["padding", "refreshInterval"] {
        if let Some(value) = owner_line.and_then(|line| line.get(field)) {
            line[field] = value.clone();
        }
    }
    json!({ "hooks": hooks, "statusLine": line })
}

pub(crate) const LOCAL_SETTINGS: &str = ".claude/settings.local.json";

/// The main checkout whose `LOCAL_SETTINGS` Claude Code reads for a start in `cwd`, for one in a
/// linked worktree too (2.1.211). `None` where `cwd` is that checkout.
pub(crate) fn local_settings_root(cwd: &Path, env: &Environment) -> Option<PathBuf> {
    // Not on Windows, and not for a repository that is the home directory itself.
    main_checkout(cwd).filter(|root| {
        root != cwd
            && host_os() != HostOs::Windows
            && env.get(OsStr::new("HOME")).map(Path::new) != Some(root)
    })
}

/// The settings files the person can write, the strongest first, and whether each lies in the
/// project. A repository's own `LOCAL_SETTINGS` is the one at its main checkout's root; one in the
/// starting folder counts below it.
fn owner_files(home: &Path, cwd: &Path, env: &Environment) -> Vec<(PathBuf, bool)> {
    local_settings_root(cwd, env)
        .map(|root| (root.join(LOCAL_SETTINGS), true))
        .into_iter()
        .chain([
            (cwd.join(LOCAL_SETTINGS), true),
            (cwd.join(".claude/settings.json"), true),
            (home.join("settings.json"), false),
        ])
        .collect()
}

fn owner_settings(home: &Path, cwd: &Path, env: &Environment) -> Vec<Value> {
    owner_files(home, cwd, env)
        .iter()
        .filter_map(|(path, _)| load(path))
        .collect()
}

const NO_BYPASS: &str = "disableBypassPermissionsMode";
const MANAGED_FILE: &str = "managed-settings.json";

pub(crate) fn forbids_bypass(settings: &Value) -> bool {
    settings["permissions"][NO_BYPASS] == "disable"
}

/// Whether Claude Code's own settings forbid the mode that full access asks for. The key locks the
/// mode from any of the files, so no file outweighs another here.
pub(crate) fn forbids_full_access(home: &Path, cwd: &Path, env: &Environment) -> bool {
    owner_settings(home, cwd, env)
        .iter()
        .chain(&managed_settings(env))
        .any(forbids_bypass)
}

/// One settings file of a launch as its layer.
pub(crate) struct Layer {
    pub settings: Value,
    /// It lies in the project, so Claude Code takes less from it.
    pub project: bool,
}

/// Every settings file of a launch that is there, the strongest first. `None`: one of them cannot
/// be read, or a policy that ADE does not read stands above them.
pub(crate) fn settings_layers(home: &Path, cwd: &Path, env: &Environment) -> Option<Vec<Layer>> {
    // What the company's server sent last, and the policies the system keeps outside files.
    let mut elsewhere = vec![home.join("remote-settings.json")];
    if host_os() == HostOs::Macos {
        let profiles = Path::new("/Library/Managed Preferences");
        let user = env.get(OsStr::new("USER")).map(|user| profiles.join(user));
        elsewhere.extend(
            [Some(profiles.into()), user]
                .into_iter()
                .flatten()
                .map(|dir: PathBuf| dir.join("com.anthropic.claudecode.plist")),
        );
    }
    if ade_platform::policy_value_exists(r"SOFTWARE\Policies\ClaudeCode", "Settings")
        || !elsewhere
            .iter()
            .all(|path| matches!(path.try_exists(), Ok(false)))
    {
        return None;
    }
    layers_in(&managed_dir(env)?, home, cwd, env)
}

pub(in crate::agents) fn layers_in(
    managed: &Path,
    home: &Path,
    cwd: &Path,
    env: &Environment,
) -> Option<Vec<Layer>> {
    let mut machine = managed_files(managed).ok()?;
    machine.reverse();
    let files = machine.into_iter().map(|path| (path, false));
    let mut layers = Vec::new();
    for (path, project) in files.chain(owner_files(home, cwd, env)) {
        if let Some(settings) = read(&path).ok()? {
            layers.push(Layer { settings, project });
        }
    }
    Some(layers)
}

/// The settings a file holds; `None` for no file. `Err`: it is there and cannot be read.
fn read(path: &Path) -> io::Result<Option<Value>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .filter(Value::is_object)
            .map(Some)
            .ok_or_else(|| io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn load(path: &Path) -> Option<Value> {
    read(path).ok().flatten()
}

fn managed_settings(env: &Environment) -> Option<Value> {
    managed_dir(env).map(|dir| managed_settings_in(&dir))
}

fn managed_dir(env: &Environment) -> Option<PathBuf> {
    match std::env::consts::OS {
        "linux" => Some("/etc/claude-code".into()),
        "macos" => Some("/Library/Application Support/ClaudeCode".into()),
        "windows" => Some(Path::new(env.get(OsStr::new("ProgramFiles"))?).join("ClaudeCode")),
        _ => None,
    }
}

/// The machine's settings files in the order they apply, a later one over an earlier one.
fn managed_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = match fs::read_dir(dir.join("managed-settings.d")) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    files.retain(|path| {
        path.file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| !name.starts_with('.') && name.ends_with(".json"))
    });
    files.sort_unstable();
    files.insert(0, dir.join(MANAGED_FILE));
    Ok(files)
}

fn managed_settings_in(dir: &Path) -> Value {
    let base = dir.join(MANAGED_FILE);
    let mut settings = load(&base).unwrap_or_else(|| json!({}));
    for file in managed_files(dir).unwrap_or_default() {
        if file != base
            && let Some(overlay) = load(&file)
        {
            for key in ["allowManagedHooksOnly", "disableAllHooks"] {
                if let Some(value) = overlay.get(key) {
                    settings[key] = value.clone();
                }
            }
            if forbids_bypass(&overlay) {
                settings["permissions"] = json!({ NO_BYPASS: "disable" });
            }
        }
    }
    settings
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Claude launch requires UTF-8 settings and hook paths",
        )
    })
}

#[cfg(test)]
mod bypass_tests;
#[cfg(test)]
mod checkout_tests;
#[cfg(test)]
mod hook_shape_tests;
#[cfg(test)]
mod interrupt_tests;
