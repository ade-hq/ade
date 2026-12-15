//! The pinned OpenCode 2 adapter. The registry keeps normal product admission disabled.

pub(crate) mod monitor;
pub(crate) mod quota;
pub(crate) mod server;

use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

use ade_platform::{Environment, LaunchSpec, Platform};
use serde_json::{Value, json};

use crate::{
    clients::OPENCODE_ROOTS,
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode, AdapterState,
        AdapterVerification,
    },
};

use super::claude::{Generation, LaunchPlan, LaunchRequest, LaunchedGeneration};

pub(crate) const SETTINGS: &str = "opencode-settings.json";
pub(crate) const TOOL_PLUGIN_DIR: &str = "opencode-tool-environment";
const TOOL_PLUGIN: &str = "opencode-tool-environment/index.ts";
const TEMP: [&str; 3] = ["TMPDIR", "TMP", "TEMP"];
const PASSWORD: &str = "OPENCODE_PASSWORD";

pub(crate) fn pinned(version: &str) -> bool {
    matches!(version.trim(), "2.4.1" | "2.5.1")
}

fn tool_environment(env: &Environment) -> Vec<(&'static str, OsString)> {
    OPENCODE_ROOTS
        .iter()
        .map(|root| root.variable)
        .chain(TEMP)
        .map(|name| {
            (
                name,
                env.get(OsStr::new(name)).unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

pub(crate) fn original_tool_env(env: &Environment) -> serde_json::Map<String, Value> {
    OPENCODE_ROOTS
        .iter()
        .map(|root| root.variable)
        .chain(TEMP)
        .map(|name| {
            let value = env.get(OsStr::new(&saved_name(name))).unwrap_or_default();
            (name.into(), json!(value.to_string_lossy()))
        })
        .collect()
}

fn saved_name(name: &str) -> String {
    format!("ADE_OPENCODE_TOOL_{name}")
}

pub(crate) fn prepare_home(platform: &Platform, home: &Path) -> io::Result<()> {
    let paths = &platform.paths;
    let canonical = paths.canonicalize(home).map_err(io::Error::other)?;
    for relative in OPENCODE_ROOTS
        .iter()
        .flat_map(|root| {
            let base = PathBuf::from(root.account_child);
            [base.clone(), base.join("opencode")]
        })
        .chain([PathBuf::from("tmp"), PathBuf::from("pty")])
    {
        let child = home.join(&relative);
        // Refuse a redirected vendor tree before running the probe or server.
        paths.ensure_private_dir(&child).map_err(io::Error::other)?;
        let resolved = paths.canonicalize(&child).map_err(io::Error::other)?;
        if resolved.as_path() != canonical.as_path().join(relative) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

pub(crate) fn isolated_environment(mut env: Environment, home: &Path) -> Environment {
    // Save all three temporary settings: an unset owner setting must override
    // the scoped value even when the vendor shell spawner extends its parent.
    let originals = tool_environment(&env);
    let overrides: Vec<_> = env
        .names()
        .filter(|name| {
            name.to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("OPENCODE_")
        })
        .map(OsStr::to_owned)
        .collect();
    for name in overrides {
        env.remove(&name);
    }
    for (name, value) in originals {
        env.set(saved_name(name), value);
    }
    for root in OPENCODE_ROOTS {
        env.set(
            root.variable,
            home.join(root.account_child).into_os_string(),
        );
    }
    for name in TEMP {
        env.set(name, home.join("tmp").into_os_string());
    }
    env.set("OPENCODE_DISABLE_AUTOUPDATE", "1");
    env.set("OPENCODE_PTY_SOCKET_DIR", home.join("pty").into_os_string());
    env
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 200
        && id.strip_prefix("ses_").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        })
}

pub(crate) fn launch(
    request: LaunchRequest<'_>,
    env: Environment,
    at: i64,
) -> io::Result<LaunchPlan> {
    let account = request.account;
    if !account.program.is_absolute() || !account.client_version.as_deref().is_some_and(pinned) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "An exact OpenCode 2 release is required",
        ));
    }
    let home = account
        .home
        .as_deref()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "OpenCode 2 requires an isolated account home",
            )
        })?;
    let (mode, id) = match request.resume {
        Some(session) => {
            let id = session
                .id
                .as_deref()
                .filter(|id| valid_id(id))
                .filter(|_| {
                    session.client == AccountClient::OpenCode2
                        && session.verification == AdapterVerification::Verified
                        && session.resumable
                })
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "OpenCode 2 requires a verified session",
                    )
                })?;
            (AdapterSessionMode::Resume, Some(id.to_owned()))
        }
        None => (AdapterSessionMode::New, None),
    };
    model_selection(request.model, request.effort)?;
    let mut env = isolated_environment(env, home);
    env.set(
        "OPENCODE_CONFIG",
        request.generation_dir.join(SETTINGS).into_os_string(),
    );
    let args = request
        .prompt
        .map(|prompt| vec![OsString::from("--prompt"), prompt.into()])
        .unwrap_or_default();
    let recorded = json!({
        "client": AccountClient::OpenCode2,
        "adapter_version": AccountClient::OpenCode2.definition().adapter.version(),
        "program": account.program,
        "args": if request.prompt.is_some() { vec!["--prompt", "<prompt>"] } else { Vec::new() },
        "env_names": env.names().map(|name| name.to_string_lossy()).collect::<Vec<_>>(),
        "model": request.model, "effort": request.effort, "session_mode": mode,
        "session_id": id, "account_id": account.account_id, "resolved_by": account.resolved_by,
    });
    let binding = AdapterBinding {
        role_id: request.role_id.into(),
        client: AccountClient::OpenCode2,
        session_mode: mode,
        model: request.model.map(str::to_owned),
        effort: request.effort.map(str::to_owned),
        session: AdapterSession {
            client: AccountClient::OpenCode2,
            id,
            bound_by: None,
            verification: AdapterVerification::Pending,
            resumable: false,
            bound_at: None,
        },
        state: AdapterState::Starting,
        state_since: timestamp(at),
        idle_confirmed_at: None,
        limit: None,
        last_error: None,
        usage: None,
        notes: Vec::new(),
        gate_stop: None,
    };
    let mut generation = Generation::launched(LaunchedGeneration {
        binding,
        generation: request.generation,
        home: home.to_owned(),
        previous: request.resume.cloned(),
        prompt_passed: request.prompt.is_some(),
        reports_enabled: true,
    });
    generation
        .client_version
        .clone_from(&account.client_version);
    Ok(LaunchPlan {
        spec: LaunchSpec {
            program: account.program.clone(),
            args,
            cwd: request.cwd.into(),
            env,
            tag: format!("{}:{}", request.terminal_id, request.generation),
            sandbox: None,
        },
        generation,
        settings: Some(json!({"plugins": [request.generation_dir.join(TOOL_PLUGIN_DIR)]})),
        files: Vec::new(),
        recorded,
    })
}

pub(crate) fn model_selection(
    model: Option<&str>,
    variant: Option<&str>,
) -> io::Result<Option<Value>> {
    match (
        model.and_then(|model| model.split_once('/')),
        model,
        variant,
    ) {
        (Some((provider, model)), _, variant) if !provider.is_empty() && !model.is_empty() => {
            let mut selection = json!({"providerID": provider, "id": model});
            if let Some(variant) = variant {
                selection["variant"] = json!(variant);
            }
            Ok(Some(selection))
        }
        (None, None, None) => Ok(None),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an OpenCode provider/model before setting a variant",
        )),
    }
}

pub(crate) fn write_tool_plugin(platform: &Platform, dir: &Path) -> io::Result<()> {
    crate::lan::records::write_private(
        platform.paths.as_ref(),
        &dir.join(TOOL_PLUGIN),
        include_bytes!("opencode/tool-environment.mjs"),
    )
    .map_err(|_| io::Error::other("could not write the OpenCode tool environment plugin"))
}

pub(crate) fn generated_files() -> [PathBuf; 2] {
    [PathBuf::from(SETTINGS), PathBuf::from(TOOL_PLUGIN)]
}
