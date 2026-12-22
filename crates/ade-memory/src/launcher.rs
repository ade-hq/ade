//! The `ade-memory` launcher (homes.md 4.2 and 4.3): the program every memory entry runs. It is the
//! core binary in a second mode, started as `<data>/bin/ade-memory` or as `ade-core --ade-memory`.
//!
//! It reads which mode this launch is in from the variables the launch carries:
//!
//! - `ADE_MEMORY_PROJECT=<name>`: option A, his Basic Memory project of that name.
//! - `ADE_MEMORY_DIR=<workspace>`: option B, ADE's workspace and pinned runtime.
//! - neither, or both, or a check that fails: an MCP server with no tools, so a session outside ADE,
//!   a project with memory off and a refused configuration never reach any notes.
//!
//! In both modes it removes every inherited `BASIC_MEMORY_*` variable and replaces itself with
//! `basic-memory mcp --project <name>`.

use std::{
    ffi::{OsStr, OsString},
    fmt,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use ade_platform::{
    HostOs, copy_executable, host_os, link_executable, refresh_copy, replace_process,
};
use serde_json::{Value, json};

use crate::{
    bundled::{self, ModelNetwork, ModelState, PROJECT_NAME},
    config::{EnvMap, ProjectMode, config_dir, process_env, read_summary},
    detect::{Installation, OwnerOption, choose, detect},
    without_basic_memory,
};

pub const OWNER_PROJECT_VAR: &str = "ADE_MEMORY_PROJECT";
pub const BUNDLED_DIR_VAR: &str = "ADE_MEMORY_DIR";
/// Option B: whether the owner lets the model be fetched (`allowed` or `never`, see `ModelNetwork`).
pub const MODEL_NETWORK_VAR: &str = "ADE_MEMORY_MODEL_NETWORK";
/// The name of the launcher file under `<data>/bin/`.
pub const LAUNCHER_NAME: &str = "ade-memory";
/// The flag that starts the launcher from the core binary itself.
pub const LAUNCHER_FLAG: &str = "--ade-memory";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoToolsReason {
    /// Neither variable: a session outside ADE, or a project with memory off.
    NotInAProject,
    /// Both variables: the launch is ambiguous.
    BothModes,
    /// Option A: his installation is not the verified one any more (4.1) or has no such project.
    OwnerNotUsable(Installation),
    OwnerProjectMissing,
    OwnerProjectNotLocal,
    /// Option B: the workspace folder is not an absolute path.
    WorkspaceNotAbsolute,
    /// Option B: the workspace config is missing or not one ADE wrote.
    WorkspaceConfig,
    /// Option B: a config without `auto_update: false` is refused (4.3 "No updates").
    AutoUpdateNotOff,
    RuntimeMissing,
    /// Option B: the owner chose that the model is never fetched, and the cache holds a partial one
    /// (a fetch that stopped): the launcher neither connects nor serves a broken model.
    ModelIncomplete,
}

impl fmt::Display for NoToolsReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotInAProject => "no ADE project with memory on",
            Self::BothModes => "both memory modes are set",
            Self::OwnerNotUsable(_) => "the installed Basic Memory is not a verified version",
            Self::OwnerProjectMissing => "his Basic Memory has no such project",
            Self::OwnerProjectNotLocal => "that project of his Basic Memory is not local",
            Self::WorkspaceNotAbsolute => "the workspace folder is not an absolute path",
            Self::WorkspaceConfig => "the workspace config is missing or not ADE's",
            Self::AutoUpdateNotOff => "the workspace config does not set auto_update to false",
            Self::RuntimeMissing => "the bundled runtime is not provisioned",
            Self::ModelIncomplete => {
                "the embedding model in the cache is incomplete and may not be fetched"
            }
        })
    }
}

/// The process to start in place of the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The child's whole environment.
    pub env: EnvMap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    NoTools(NoToolsReason),
    Run(Spawn),
}

/// Decide what this launch is, from its environment alone and without starting anything. `home` is
/// the user's home (for his config folder), `data_dir` ADE's data folder (for the bundled runtime).
pub fn decide(env: &EnvMap, home: &Path, data_dir: &Path) -> Decision {
    let value = |name: &str| {
        env.get(OsStr::new(name))
            .filter(|value| !value.is_empty())
            .cloned()
    };
    match (value(OWNER_PROJECT_VAR), value(BUNDLED_DIR_VAR)) {
        (None, None) => Decision::NoTools(NoToolsReason::NotInAProject),
        (Some(_), Some(_)) => Decision::NoTools(NoToolsReason::BothModes),
        (Some(project), None) => owner(env, home, &project),
        (None, Some(dir)) => bundled(env, data_dir, Path::new(&dir)),
    }
}

/// Option A. His version is read again at every launch (4.1); routing stays his, so ADE sets no
/// routing variable, only his config folder and `BASIC_MEMORY_AUTO_UPDATE=false`.
fn owner(env: &EnvMap, home: &Path, project: &OsStr) -> Decision {
    let found = detect(env, home);
    let installation = choose(found.as_ref(), OwnerOption::Mine);
    let (Installation::Owner, Some(found)) = (&installation, found) else {
        return Decision::NoTools(NoToolsReason::OwnerNotUsable(installation));
    };
    let Some(name) = project.to_str() else {
        return Decision::NoTools(NoToolsReason::OwnerProjectMissing);
    };
    match found
        .config
        .as_ref()
        .ok()
        .and_then(|c| c.projects.get(name))
    {
        None => return Decision::NoTools(NoToolsReason::OwnerProjectMissing),
        Some(ProjectMode::Local) => {}
        Some(_) => return Decision::NoTools(NoToolsReason::OwnerProjectNotLocal),
    }
    let mut child = without_basic_memory(env);
    child.insert(
        "BASIC_MEMORY_CONFIG_DIR".into(),
        config_dir(env, home).into_os_string(),
    );
    child.insert("BASIC_MEMORY_AUTO_UPDATE".into(), "false".into());
    Decision::Run(Spawn {
        program: found.program,
        args: mcp_args(name),
        env: child,
    })
}

/// Option B: the pinned runtime on the workspace's own config.
fn bundled(env: &EnvMap, data_dir: &Path, dir: &Path) -> Decision {
    if !dir.is_absolute() {
        return Decision::NoTools(NoToolsReason::WorkspaceNotAbsolute);
    }
    let bm = dir.join("bm");
    let Ok(config) = read_summary(&bm) else {
        return Decision::NoTools(NoToolsReason::WorkspaceConfig);
    };
    if config.auto_update != Some(false) {
        return Decision::NoTools(NoToolsReason::AutoUpdateNotOff);
    }
    let local_only = config.projects.len() == 1
        && config.projects.get(PROJECT_NAME) == Some(&ProjectMode::Local)
        && !config.cloud_api_key_set
        && config
            .database_backend
            .as_deref()
            .is_none_or(|b| b == "sqlite");
    if !local_only {
        return Decision::NoTools(NoToolsReason::WorkspaceConfig);
    }
    // The notes it serves are the ones its config names: an absolute folder that exists.
    let notes_ok = config
        .project_paths
        .get(PROJECT_NAME)
        .map(Path::new)
        .is_some_and(|notes| notes.is_absolute() && notes.is_dir());
    if !notes_ok {
        return Decision::NoTools(NoToolsReason::WorkspaceConfig);
    }
    let Some(_marker) = bundled::ready_runtime(data_dir) else {
        return Decision::NoTools(NoToolsReason::RuntimeMissing);
    };
    let mut child = without_basic_memory(env);
    child.insert("BASIC_MEMORY_CONFIG_DIR".into(), bm.into_os_string());
    // The explicit local routing the server sets itself for its HTTP transports; over stdio it
    // honours whatever it inherits [bm-src `cli/commands/mcp.py`].
    child.insert("BASIC_MEMORY_FORCE_LOCAL".into(), "true".into());
    child.insert("BASIC_MEMORY_EXPLICIT_ROUTING".into(), "true".into());
    child.insert(
        "FASTEMBED_CACHE_PATH".into(),
        bundled::fastembed_cache(data_dir).into_os_string(),
    );
    // No connection is made for the model when it is complete in the cache, or when the owner chose
    // that it is never fetched. Otherwise Basic Memory fetches it from upstream on first semantic
    // use (4.3 "Offline"). An absent choice is the contract's default, `allowed`.
    let network = env
        .get(OsStr::new(MODEL_NETWORK_VAR))
        .filter(|value| !value.is_empty())
        .map_or(ModelNetwork::Allowed, |value| {
            ModelNetwork::parse(&value.to_string_lossy())
        });
    match (bundled::model_state(data_dir), network) {
        (ModelState::Complete, _) | (ModelState::Absent, ModelNetwork::Never) => {
            child.insert("HF_HUB_OFFLINE".into(), "1".into());
        }
        // The cache names a partial model: with the network allowed it stays online so FastEmbed
        // can repair it; with the network off it is reported, not served.
        (ModelState::Partial, ModelNetwork::Never) => {
            return Decision::NoTools(NoToolsReason::ModelIncomplete);
        }
        (ModelState::Absent | ModelState::Partial, ModelNetwork::Allowed) => {}
    }
    Decision::Run(Spawn {
        program: bundled::runtime_program(data_dir),
        args: mcp_args(PROJECT_NAME),
        env: child,
    })
}

fn mcp_args(project: &str) -> Vec<OsString> {
    ["mcp", "--project", project]
        .into_iter()
        .map(OsString::from)
        .collect()
}

/// The data folder a launcher started as `<data>/bin/ade-memory` lives in.
pub fn data_dir_of_launcher(argv0: &Path) -> Option<PathBuf> {
    let bin = argv0.parent()?;
    (argv0.is_absolute() && bin.file_name() == Some(OsStr::new("bin")))
        .then(|| bin.parent().map(Path::to_path_buf))?
}

/// Make `<data>/bin/ade-memory` (`ade-memory.exe` on Windows) a link to the core binary, so an
/// entry can name one path.
pub fn install_launcher(data_dir: &Path, core: &Path) -> io::Result<PathBuf> {
    install_link(data_dir, core, &launcher_file_name())
}

/// Make `<data>/bin/<file_name>` a link to the core binary: the one way every per-launch program of
/// ADE (`ade-memory`, `ade-mcp`, `ade`) gets a path an entry can name. On Windows it is a copy, kept
/// current by [`refresh_copy`]: one that an agent runs stays as it is and is no error.
pub fn install_link(data_dir: &Path, core: &Path, file_name: &str) -> io::Result<PathBuf> {
    let bin = data_dir.join("bin");
    let link = bin.join(file_name);
    if host_os() == HostOs::Windows {
        refresh_copy(core, &link, copy_executable)?;
        return Ok(link);
    }
    std::fs::create_dir_all(&bin)?;
    if std::fs::read_link(&link).is_ok_and(|target| target == core) {
        return Ok(link);
    }
    match std::fs::remove_file(&link) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    link_executable(core, &link)?;
    Ok(link)
}

/// The file name of the launcher under `<data>/bin/`.
pub fn launcher_file_name() -> String {
    exe_file_name(LAUNCHER_NAME)
}

/// The file name of a program of ADE under `<data>/bin/`: with `.exe` on Windows, where a program
/// is found by its extension, and as is elsewhere.
pub fn exe_file_name(stem: &str) -> String {
    if host_os() == HostOs::Windows {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

/// The entry point of the second mode. `args` are the arguments after the program name; `argv0` is
/// the name the program was started by. With the flag the data folder follows it
/// (`ade-core --ade-memory <data dir>`); started as `<data>/bin/ade-memory` it is the folder above.
pub fn launcher_main(argv0: &Path, mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let data_dir = if argv0
        .file_stem()
        .is_some_and(|stem| stem == OsStr::new(LAUNCHER_NAME))
    {
        data_dir_of_launcher(argv0)
    } else {
        // `--ade-memory <data dir>`: the flag itself was consumed by the caller.
        args.next()
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let home = home_dir(&process_env());
    let decision = match (data_dir, home) {
        (Some(data_dir), Some(home)) => decide(&process_env(), &home, &data_dir),
        _ => Decision::NoTools(NoToolsReason::NotInAProject),
    };
    match decision {
        Decision::Run(spawn) => start(spawn),
        Decision::NoTools(reason) => no_tools(&reason),
    }
}

fn home_dir(env: &EnvMap) -> Option<PathBuf> {
    let name = if host_os() == HostOs::Windows {
        "USERPROFILE"
    } else {
        "HOME"
    };
    env.get(OsStr::new(name))
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

fn no_tools(reason: &NoToolsReason) -> ExitCode {
    let _ = writeln!(io::stderr(), "ade-memory: no tools: {reason}");
    let stdin = io::stdin();
    match serve_no_tools(stdin.lock(), io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Start Basic Memory in place of the launcher (on Windows, run it to its end).
fn start(spawn: Spawn) -> ExitCode {
    let mut command = std::process::Command::new(&spawn.program);
    command.args(&spawn.args).env_clear().envs(&spawn.env);
    match replace_process(&mut command) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "ade-memory: cannot start Basic Memory: {error}"
            );
            no_tools(&NoToolsReason::RuntimeMissing)
        }
    }
}

/// An MCP server over stdio with no tools: newline-delimited JSON-RPC, `initialize`, `ping` and
/// `tools/list` answered, notifications ignored, anything else an error. It ends at end of input.
pub fn serve_no_tools(reader: impl BufRead, writer: impl Write) -> io::Result<()> {
    serve_no_tools_as("ade-memory", reader, writer)
}

/// [`serve_no_tools`] under another server name (`ade-mcp` answers as the server it stands for).
pub fn serve_no_tools_as(
    name: &str,
    reader: impl BufRead,
    mut writer: impl Write,
) -> io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id")) else {
            continue;
        };
        if id.is_null() {
            continue;
        }
        let reply = match method {
            "initialize" => json!({"jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": message["params"]["protocolVersion"]
                    .as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": name, "version": env!("CARGO_PKG_VERSION")},
            }}),
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": []}}),
            _ => json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "method not found"}}),
        };
        writeln!(writer, "{reply}")?;
        writer.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_variable_no_tools_and_two_variables_no_tools() {
        let env = EnvMap::new();
        assert_eq!(
            decide(&env, Path::new("/h"), Path::new("/d")),
            Decision::NoTools(NoToolsReason::NotInAProject)
        );
        let mut env = EnvMap::new();
        env.insert(OWNER_PROJECT_VAR.into(), "ade-x".into());
        env.insert(BUNDLED_DIR_VAR.into(), "/w".into());
        assert_eq!(
            decide(&env, Path::new("/h"), Path::new("/d")),
            Decision::NoTools(NoToolsReason::BothModes)
        );
    }

    #[test]
    fn the_launcher_finds_its_data_folder_from_its_own_path() {
        let data = std::env::temp_dir().join("ade");
        assert_eq!(
            data_dir_of_launcher(&data.join("bin").join("ade-memory")),
            Some(data.clone())
        );
        assert_eq!(data_dir_of_launcher(&data.join("ade-memory")), None);
        assert_eq!(data_dir_of_launcher(Path::new("bin/ade-memory")), None);
    }

    #[test]
    fn a_server_with_no_tools_answers_the_handshake() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"x"}}"#,
            "\n",
        );
        let mut out = Vec::new();
        serve_no_tools(input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "ade-memory");
        assert_eq!(replies[1]["result"]["tools"], json!([]));
        assert_eq!(replies[2]["error"]["code"], -32601);
    }
}
