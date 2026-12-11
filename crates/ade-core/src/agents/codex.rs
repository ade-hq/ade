//! Codex interactive launches. A pending session cannot authorize rollout reads.

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use ade_platform::{Environment, LaunchSpec};
use serde_json::json;

use crate::{
    accounts::CODEX_OVERRIDES,
    claude::{Generation, LaunchPlan, LaunchRequest},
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
    if request.resume.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Codex resume requires a launch-correlated session",
        ));
    }
    if let Some(home) = &request.account.home {
        env.set("CODEX_HOME", home.as_os_str());
    } else {
        env.remove(OsStr::new("CODEX_HOME"));
    }
    if request.account.kind == AccountKind::Subscription {
        for name in CODEX_OVERRIDES {
            env.remove(OsStr::new(name));
        }
    }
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
    let session = AdapterSession {
        client: AccountClient::Codex,
        id: None,
        bound_by: None,
        verification: AdapterVerification::Pending,
        resumable: false,
        bound_at: None,
    };
    let binding = AdapterBinding {
        role_id: request.role_id.into(),
        client: AccountClient::Codex,
        session_mode: AdapterSessionMode::New,
        model: request.model.map(str::to_owned),
        effort: request.effort.map(str::to_owned),
        session,
        state: AdapterState::Starting,
        state_since: timestamp(at),
        idle_confirmed_at: None,
        limit: None,
        last_error: None,
        usage: None,
        notes: vec![AdapterNote::SessionPending],
        gate_stop: None,
    };
    let generation = Generation::new_unbound(
        binding,
        request.generation,
        codex_home(&spec, request.owner_home),
    );
    let env_names: Vec<_> = spec
        .env
        .names()
        .map(|name| name.to_string_lossy())
        .collect();
    let recorded = json!({
        "client": AccountClient::Codex, "program": spec.program, "args": recorded_args,
        "env_names": env_names, "model": request.model, "effort": request.effort,
        "session_mode": AdapterSessionMode::New, "account_id": request.account.account_id,
        "resolved_by": request.account.resolved_by,
    });
    Ok(LaunchPlan {
        spec,
        generation,
        settings: None,
        files: Vec::new(),
        recorded,
    })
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

fn codex_home(spec: &LaunchSpec, owner_home: &Path) -> PathBuf {
    spec.env
        .get(OsStr::new("CODEX_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| owner_home.join(".codex"))
}

impl LaunchPlan {
    /// A Codex launch (adapters.md 4.3).
    pub fn build_codex(request: LaunchRequest<'_>, env: Environment, at: i64) -> io::Result<Self> {
        launch(request, env, at)
    }
}
