//! Codex interactive launches. A pending session cannot authorize rollout reads.

pub(crate) mod resume_rights;
pub(crate) mod usage;

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use ade_platform::{Environment, LaunchSpec};
use serde_json::json;

use crate::{
    accounts::{CODEX_OVERRIDES, billing_route},
    claude::{Generation, LaunchAccount, LaunchPlan, LaunchRequest, LaunchedGeneration},
    homes::codex_hooks,
    supervisor::timestamp,
    wire::{
        accounts::AccountKind,
        agents::{
            AccountClient, AdapterBinding, AdapterNote, AdapterSession, AdapterSessionMode,
            AdapterState, AdapterVerification,
        },
    },
};

pub(crate) fn launch(
    request: LaunchRequest<'_>,
    mut env: Environment,
    at: i64,
) -> io::Result<LaunchPlan> {
    // adapters.md 5.2: only a verified binding resumes, as `codex resume <id>`.
    let resume = match request.resume {
        Some(session) => Some(
            session
                .id
                .clone()
                .filter(|id| uuid::Uuid::parse_str(id).is_ok())
                .filter(|_| {
                    session.verification == AdapterVerification::Verified
                        && session.client == AccountClient::Codex
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Codex resume requires a verified session",
                    )
                })?,
        ),
        None => None,
    };
    account_environment(&mut env, request.account);
    env.set("ADE_TERMINAL_ID", request.terminal_id);
    env.set("ADE_GENERATION", request.generation.to_string());
    env.set("ADE_ROLE_ID", request.role_id);

    let mut args = vec!["--no-daemon".to_owned()];
    if let Some(model) = request.model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = request.effort {
        args.extend([
            "-c".into(),
            format!(
                "model_reasoning_effort={}",
                toml::Value::String(effort.into())
            ),
        ]);
    }
    if let Some(id) = &resume {
        args.extend(["resume".into(), id.clone()]);
    }
    let mut recorded_args = args.clone();
    if let Some(prompt) = request.prompt {
        if prompt.len() > 64 * 1024 || prompt.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Codex prompt",
            ));
        }
        args.extend(["--".into(), prompt.into()]);
        recorded_args.extend(["--".into(), "<prompt>".into()]);
    }
    let mut spec = LaunchSpec {
        program: request.account.program.clone(),
        args: args.into_iter().map(Into::into).collect(),
        cwd: request.cwd.into(),
        env,
        tag: format!("{}:{}", request.terminal_id, request.generation),
        sandbox: None,
    };
    let forwarder = request.forwarder.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Codex notifier path must be UTF-8",
        )
    })?;
    install_notify(&mut spec, request.owner_home, forwarder);
    // Owner notifier arguments can carry settings that do not belong in launch records.
    recorded_args.splice(0..0, ["-c".into(), "notify=<forwarder>".into()]);
    // A resume expects its id: the generation binds it once the admitted process reports it
    // (homes.md 3.3); until then it is pending, and another id makes it unverified.
    let mode = if resume.is_some() {
        AdapterSessionMode::Resume
    } else {
        AdapterSessionMode::New
    };
    let session = AdapterSession {
        client: AccountClient::Codex,
        id: resume.clone(),
        bound_by: None,
        verification: AdapterVerification::Pending,
        resumable: false,
        bound_at: None,
    };
    let binding = AdapterBinding {
        role_id: request.role_id.into(),
        client: AccountClient::Codex,
        session_mode: mode,
        model: request.model.map(str::to_owned),
        effort: request.effort.map(str::to_owned),
        session,
        // Codex emits SessionStart on its first turn. A successful PTY spawn
        // without a first prompt proves neither an idle session nor a binding.
        state: if request.prompt.is_some() {
            AdapterState::Starting
        } else {
            AdapterState::Unknown
        },
        state_since: timestamp(at),
        idle_confirmed_at: None,
        limit: None,
        last_error: None,
        usage: None,
        notes: if resume.is_some() {
            Vec::new()
        } else {
            vec![AdapterNote::SessionPending]
        },
        gate_stop: None,
        profile: None,
    };
    let generation = Generation::launched(LaunchedGeneration {
        binding,
        generation: request.generation,
        home: codex_home(&spec, request.owner_home),
        previous: request.resume.cloned(),
        prompt_passed: request.prompt.is_some(),
        reports_enabled: false,
    });
    let env_names: Vec<_> = spec
        .env
        .names()
        .map(|name| name.to_string_lossy())
        .collect();
    let recorded = json!({
        "client": AccountClient::Codex, "program": spec.program, "args": recorded_args,
        "adapter_version": AccountClient::Codex.definition().adapter.version(),
        "env_names": env_names, "model": request.model, "effort": request.effort,
        "session_mode": mode, "session_id": resume, "account_id": request.account.account_id,
        "resolved_by": request.account.resolved_by,
    });
    Ok(LaunchPlan {
        managed_prompt: None,
        antigravity_pin: None,
        spec,
        generation,
        settings: None,
        files: Vec::new(),
        texts: Vec::new(),
        recorded,
    })
}

/// What names the account to Codex.
pub(crate) fn account_environment(env: &mut Environment, account: &LaunchAccount) {
    if let Some(home) = &account.home {
        env.set("CODEX_HOME", home.as_os_str());
    } else {
        env.remove(OsStr::new("CODEX_HOME"));
    }
    if account.kind == AccountKind::Subscription {
        for name in CODEX_OVERRIDES {
            env.remove(OsStr::new(name));
        }
    }
}

pub(crate) fn install_notify(spec: &mut LaunchSpec, owner_home: &Path, executable: &str) {
    #[derive(serde::Deserialize)]
    struct Config {
        notify: Option<Vec<String>>,
    }

    let mut command = [executable, "--ade-hook", "codex_notify"]
        .map(str::to_owned)
        .to_vec();
    let path = spec
        .cwd
        .join(codex_home(spec, owner_home))
        .join("config.toml");
    if let Some(original) = std::fs::read_to_string(path)
        .ok()
        .and_then(|source| toml::from_str::<Config>(&source).ok())
        .and_then(|config| config.notify)
    {
        command.extend(original);
    }
    let array = toml::Value::Array(command.into_iter().map(toml::Value::String).collect());
    spec.args
        .splice(0..0, ["-c".into(), format!("notify={array}").into()]);
}

const INSTRUCTIONS: &str = "developer_instructions=";

/// The one key ADE adds to, in the person's `config.toml` or in ADE's own argument.
#[derive(serde::Deserialize)]
struct Instructions {
    developer_instructions: Option<String>,
}

/// The person's own `developer_instructions` in the `config.toml` of this launch's home, which a
/// value on the command line hides. `Err`: the file is there and cannot be read, or its value is
/// no text.
fn owner_instructions(spec: &LaunchSpec, owner_home: &Path) -> io::Result<Option<String>> {
    let path = spec
        .cwd
        .join(codex_home(spec, owner_home))
        .join("config.toml");
    match std::fs::read_to_string(path) {
        Ok(source) => toml::from_str::<Instructions>(&source)
            .map(|config| config.developer_instructions)
            .map_err(io::Error::other),
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(failure) => Err(failure),
    }
}

fn codex_home(spec: &LaunchSpec, owner_home: &Path) -> PathBuf {
    spec.env
        .get(OsStr::new("CODEX_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| owner_home.join(".codex"))
}

impl LaunchPlan {
    pub(crate) fn install_codex_account_key_helper(&mut self, forwarder: &Path) -> io::Result<()> {
        const DISABLE_WEB_SEARCH: &str = r#"web_search="disabled""#;
        let [provider, settings] = billing_route::owned_codex_provider(forwarder)?;
        billing_route::owned_key_environment(AccountClient::Codex, &mut self.spec.env);
        self.insert_args(
            0,
            [
                "-c".into(),
                provider.into(),
                "-c".into(),
                settings.into(),
                "-c".into(),
                DISABLE_WEB_SEARCH.into(),
            ],
            [
                "-c",
                "model_provider=\"adehq_key\"",
                "-c",
                "model_providers.adehq_key=<system key store>",
                "-c",
                DISABLE_WEB_SEARCH,
            ],
        );
        self.recorded["env_names"] = json!(
            self.spec
                .env
                .names()
                .map(OsStr::to_string_lossy)
                .collect::<Vec<_>>()
        );
        Ok(())
    }

    /// Add `text` to the one `developer_instructions` of this launch: Codex reads the last value
    /// only, so the person's own, the answer language and the introduction share it, in this
    /// order. The record shows `shown` for the text and nothing of the person's. `Err`: theirs
    /// cannot be read, and nothing was changed.
    pub(super) fn add_instructions(
        &mut self,
        text: &str,
        shown: &str,
        owner_home: &Path,
    ) -> io::Result<()> {
        let ours = self
            .spec
            .args
            .windows(2)
            .position(|pair| {
                pair[0] == "-c"
                    && pair[1]
                        .to_str()
                        .is_some_and(|value| value.starts_with(INSTRUCTIONS))
            })
            .map(|at| at + 1);
        let before = match ours.and_then(|at| self.spec.args[at].to_str()) {
            Some(value) => {
                toml::from_str::<Instructions>(value)
                    .map_err(io::Error::other)?
                    .developer_instructions
            }
            None => owner_instructions(&self.spec, owner_home)?,
        };
        let joined = match before.filter(|before| !before.trim().is_empty()) {
            Some(before) => format!("{before}\n\n{text}"),
            None => text.to_owned(),
        };
        let value = format!("{INSTRUCTIONS}{}", toml::Value::String(joined));
        let Some(at) = ours else {
            self.insert_args(
                0,
                ["-c".into(), value.into()],
                ["-c", &format!("{INSTRUCTIONS}{shown}")],
            );
            return Ok(());
        };
        self.spec.args[at] = value.into();
        if let Some(recorded) = self.recorded["args"].as_array_mut().and_then(|args| {
            args.iter_mut().find(|arg| {
                arg.as_str()
                    .is_some_and(|value| value.starts_with(INSTRUCTIONS))
            })
        }) {
            *recorded = format!("{}{shown}", recorded.as_str().unwrap_or(INSTRUCTIONS)).into();
        }
        Ok(())
    }

    /// A Codex launch (adapters.md 4.3).
    pub fn build_codex(request: LaunchRequest<'_>, env: Environment, at: i64) -> io::Result<Self> {
        launch(request, env, at)
    }

    pub(crate) fn install_scoped_codex_hooks(&mut self, data: &Path, version: Option<&str>) {
        if !version.is_some_and(supports_scoped_hooks) {
            return;
        }
        let mut flags = codex_hooks::session_flags(data);
        flags.extend(codex_hooks::prompt_context_flags(data));
        self.spec.args.splice(0..0, flags.iter().map(Into::into));
        if let Some(recorded) = self.recorded["args"].as_array_mut() {
            recorded.splice(0..0, flags.into_iter().map(Into::into));
        }
        self.generation.codex_scoped_hooks = true;
        self.generation.codex_prompt_context_hook = true;
    }
}

/// Takes Codex's own version line and the bare number the version cache keeps.
pub(crate) fn supports_scoped_hooks(version: &str) -> bool {
    let version = version.trim();
    let number = version.strip_prefix("codex-cli ").unwrap_or(version);
    let mut parts = number.split('.');
    matches!(
        (
            parts.next().and_then(|major| major.parse::<u64>().ok()),
            parts.next().and_then(|minor| minor.parse::<u64>().ok())
        ),
        (Some(0), Some(178..)) | (Some(1..), Some(_))
    )
}
