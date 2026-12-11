//! `ade-mcp` (homes.md 2.5 "Codex"): the program a Codex home's `mcp_servers.<name>` key runs, the
//! core binary in one more mode, as `ade-memory` is. It is started as `<data>/bin/ade-mcp <name>`,
//! or as `ade-core --ade-mcp <data dir> <name>`.
//!
//! Codex's home entry names the server and nothing else, so the same entry serves every project of
//! the home, and the launch decides what it does through `ADE_MCP_ON`, `<revision>:<names>`: the
//! committed revision of the catalogue the launch was made from (the wrapper reads that revision's
//! kept snapshot, never the live source) and the names of the servers on for the role's project:
//!
//! - its name is in `ADE_MCP_ON`: a local server is started in place of `ade-mcp`, with its
//!   command, arguments and environment from the catalogue record and the variables the launch
//!   environment holds; a remote server gets the stdio relay of [`relay`];
//! - otherwise, in a project where the server is off and in a `codex` started outside ADE, which
//!   has no `ADE_MCP_ON`, it answers as an MCP server with no tools, so Codex lists it empty.
//!
//! A variable the record references and the environment lacks is not guessed: the server is not
//! started and the program answers with no tools, saying which variable on stderr. A secret's
//! value is never written by ADE into an argument list or a file; it reaches the server through
//! the environment only.

pub mod relay;

use std::{
    ffi::{OsStr, OsString},
    fmt,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use ade_memory::{
    config::{EnvMap, process_env},
    launcher::{data_dir_of_launcher, install_link, serve_no_tools_as},
};
use ade_platform::{HostOs, host_os, replace_process};

use crate::{
    agents::mcp::ON_VARIABLE,
    homes::mcp_record::{Snapshot, Transport, is_variable_name, valid_name},
};

/// The name of the launcher file under `<data>/bin/`.
pub const LAUNCHER_NAME: &str = "ade-mcp";
/// The flag that starts it from the core binary itself.
pub const LAUNCHER_FLAG: &str = "--ade-mcp";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoToolsReason {
    /// Not in `ADE_MCP_ON`: the server is off for the project, or this is not an ADE launch.
    NotOn,
    BadName,
    /// `ADE_MCP_ON` is set but is not `<revision>:<names>`, or the revision has no kept snapshot.
    BadRevision,
    /// The catalogue record has no usable server of that name.
    UnknownServer,
    /// A server that needs the client's own sign-in cannot pass the relay.
    OAuthServer,
    /// The record references a variable the launch environment does not hold (its name only).
    MissingVariable(String),
    BadHeader,
    NoDataFolder,
}

impl fmt::Display for NoToolsReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOn => formatter.write_str("the server is not on for this launch"),
            Self::BadName => formatter.write_str("the server name is not usable"),
            Self::BadRevision => formatter.write_str("the catalogue revision is not usable"),
            Self::UnknownServer => formatter.write_str("the catalogue has no such server"),
            Self::OAuthServer => formatter
                .write_str("the server needs the client's own sign-in and cannot be relayed"),
            Self::MissingVariable(name) => {
                write!(formatter, "the launch environment has no variable {name}")
            }
            Self::BadHeader => formatter.write_str("a header of the server is not usable"),
            Self::NoDataFolder => formatter.write_str("ADE's data folder is not known"),
        }
    }
}

/// The process to start in place of `ade-mcp`.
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
    Relay(relay::RelayPlan),
}

/// `${NAME}` replaced by the variable's value; the name of the first one the environment lacks is
/// the error.
pub fn expand(text: &str, env: &EnvMap) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) if is_variable_name(&after[..end]) => {
                let name = &after[..end];
                let value = env
                    .get(OsStr::new(name))
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| name.to_owned())?;
                out.push_str(value);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// Decide what this start is, from its environment and the catalogue record alone, and without
/// starting anything.
pub fn decide(name: &str, env: &EnvMap, data_dir: &Path) -> Decision {
    if !valid_name(name) {
        return Decision::NoTools(NoToolsReason::BadName);
    }
    // `ADE_MCP_ON` is `<revision>:<name>,<name>`: the committed revision of the catalogue the
    // launch was made from, and the names on. The wrapper reads that revision's kept snapshot,
    // never the live source, so it starts the definition the launch hashed and supplied variables for.
    let Some(value) = env
        .get(OsStr::new(ON_VARIABLE))
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
    else {
        return Decision::NoTools(NoToolsReason::NotOn);
    };
    let Some((revision, list)) = value.split_once(':') else {
        return Decision::NoTools(NoToolsReason::BadRevision);
    };
    if !list.split(',').any(|item| item == name) {
        return Decision::NoTools(NoToolsReason::NotOn);
    }
    let Some(snapshot) = Snapshot::load(data_dir, revision) else {
        return Decision::NoTools(NoToolsReason::BadRevision);
    };
    let catalogue = snapshot.catalogue();
    let Some(server) = catalogue.get(name) else {
        return Decision::NoTools(NoToolsReason::UnknownServer);
    };
    if server.oauth {
        return Decision::NoTools(NoToolsReason::OAuthServer);
    }
    let missing = |name: String| Decision::NoTools(NoToolsReason::MissingVariable(name));
    match &server.transport {
        Transport::Stdio { command, args } => {
            let program = match expand(command, env) {
                Ok(program) => program,
                Err(name) => return missing(name),
            };
            let mut expanded = Vec::new();
            for arg in args {
                match expand(arg, env) {
                    Ok(arg) => expanded.push(OsString::from(arg)),
                    Err(name) => return missing(name),
                }
            }
            let mut child = env.clone();
            child.remove(OsStr::new(ON_VARIABLE));
            for (key, reference) in &server.env {
                if !is_variable_name(key) {
                    return Decision::NoTools(NoToolsReason::BadName);
                }
                match expand(reference, env) {
                    Ok(value) => {
                        child.insert(OsString::from(key), OsString::from(value));
                    }
                    Err(name) => return missing(name),
                }
            }
            Decision::Run(Spawn {
                program: PathBuf::from(program),
                args: expanded,
                env: child,
            })
        }
        Transport::Url { url } => {
            let url = match expand(url, env) {
                Ok(url) => url,
                Err(name) => return missing(name),
            };
            let mut headers = Vec::new();
            for (key, reference) in &server.headers {
                match expand(reference, env) {
                    Ok(value) => headers.push((key.clone(), value)),
                    Err(name) => return missing(name),
                }
            }
            Decision::Relay(relay::RelayPlan { url, headers })
        }
    }
}

/// The file name of the launcher under `<data>/bin/`.
pub fn launcher_file_name() -> String {
    if host_os() == HostOs::Windows {
        format!("{LAUNCHER_NAME}.exe")
    } else {
        LAUNCHER_NAME.to_owned()
    }
}

/// Make `<data>/bin/ade-mcp` a link to the core binary, so a Codex home's key can name one path.
pub fn install_launcher(data_dir: &Path, core: &Path) -> io::Result<PathBuf> {
    install_link(data_dir, core, &launcher_file_name())
}

/// The entry point of the mode. `args` are the arguments after the program name; with the flag the
/// data folder follows it (`ade-core --ade-mcp <data dir> <name>`), started as
/// `<data>/bin/ade-mcp` it is the folder above and the server name comes first.
pub fn launcher_main(argv0: &Path, mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let data_dir = if argv0
        .file_stem()
        .is_some_and(|stem| stem == OsStr::new(LAUNCHER_NAME))
    {
        data_dir_of_launcher(argv0)
    } else {
        args.next()
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let name = args
        .next()
        .and_then(|name| name.into_string().ok())
        .unwrap_or_default();
    let decision = match &data_dir {
        Some(data_dir) => decide(&name, &process_env(), data_dir),
        None => Decision::NoTools(NoToolsReason::NoDataFolder),
    };
    match decision {
        Decision::Run(spawn) => start(&name, spawn),
        Decision::Relay(plan) => {
            match relay::run(&plan, std::io::BufReader::new(io::stdin()), io::stdout()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    let _ = writeln!(io::stderr(), "ade-mcp: the relay stopped: {}", error.kind());
                    no_tools(&name, &NoToolsReason::BadHeader)
                }
            }
        }
        Decision::NoTools(reason) => no_tools(&name, &reason),
    }
}

fn no_tools(name: &str, reason: &NoToolsReason) -> ExitCode {
    let _ = writeln!(io::stderr(), "ade-mcp: {name}: no tools: {reason}");
    let stdin = io::stdin();
    match serve_no_tools_as(
        if name.is_empty() { LAUNCHER_NAME } else { name },
        stdin.lock(),
        io::stdout().lock(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Start the server in place of `ade-mcp` (on Windows, run it to its end).
fn start(name: &str, spawn: Spawn) -> ExitCode {
    let mut command = std::process::Command::new(&spawn.program);
    command.args(&spawn.args).env_clear().envs(&spawn.env);
    match replace_process(&mut command) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(error) => {
            let _ = writeln!(io::stderr(), "ade-mcp: {name}: cannot start it: {error}");
            no_tools(name, &NoToolsReason::UnknownServer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> EnvMap {
        pairs
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect()
    }

    const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

    /// A data folder whose kept snapshot of `REVISION` holds these files.
    fn data_with(per_project: &str, record: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        Snapshot {
            revision: REVISION.to_owned(),
            per_project: Some(per_project.to_owned()),
            everywhere: None,
            record: record.map(str::to_owned),
        }
        .keep(dir.path())
        .unwrap();
        dir
    }

    fn on(names: &str) -> String {
        format!("{REVISION}:{names}")
    }

    const SERVERS: &str = r#"{"mcpServers": {
        "docs": {"command": "/fake/docs-server", "args": ["--root", "${DOCS_ROOT}"], "env": {"DOCS_TOKEN": "${DOCS_TOKEN}"}},
        "remote": {"url": "https://mcp.example.com/mcp", "headers": {"Authorization": "Bearer ${REMOTE_TOKEN}"}},
        "signed": {"url": "https://oauth.example.com/mcp"}
    }}"#;
    const RECORD: &str = r#"{"servers": {"signed": {"oauth": true}}}"#;

    #[test]
    fn without_its_name_in_the_variable_it_has_no_tools() {
        let data = data_with(SERVERS, Some(RECORD));
        for variable in [
            env(&[]),
            env(&[("ADE_MCP_ON", "")]),
            env(&[("ADE_MCP_ON", &on("search,remote"))]),
            env(&[("ADE_MCP_ON", &on("docs2"))]),
        ] {
            assert_eq!(
                decide("docs", &variable, data.path()),
                Decision::NoTools(NoToolsReason::NotOn)
            );
        }
    }

    #[test]
    fn a_variable_that_is_not_a_revision_and_names_or_has_no_kept_snapshot_has_no_tools() {
        let data = data_with(SERVERS, Some(RECORD));
        assert_eq!(
            decide("docs", &env(&[("ADE_MCP_ON", "docs")]), data.path()),
            Decision::NoTools(NoToolsReason::BadRevision)
        );
        let other = format!("{}:docs", "f".repeat(40));
        assert_eq!(
            decide("docs", &env(&[("ADE_MCP_ON", &other)]), data.path()),
            Decision::NoTools(NoToolsReason::BadRevision)
        );
        // The live source is not read: a worktree file that differs is not seen.
        std::fs::create_dir_all(data.path().join("source/catalogue")).unwrap();
        std::fs::write(
            data.path().join("source/catalogue/mcp.jsonc"),
            r#"{"mcpServers": {"docs": {"command": "/changed/after/launch"}}}"#,
        )
        .unwrap();
        let launch = env(&[
            ("ADE_MCP_ON", &on("docs")),
            ("DOCS_ROOT", "/n"),
            ("DOCS_TOKEN", "t"),
        ]);
        let Decision::Run(spawn) = decide("docs", &launch, data.path()) else {
            panic!("a server to start");
        };
        assert_eq!(spawn.program, Path::new("/fake/docs-server"));
    }

    #[test]
    fn with_its_name_it_replaces_itself_with_the_servers_command_and_the_launch_variables() {
        let data = data_with(SERVERS, Some(RECORD));
        let launch = env(&[
            ("ADE_MCP_ON", &on("remote,docs")),
            ("DOCS_ROOT", "/notes"),
            ("DOCS_TOKEN", "t0ken"),
            ("PATH", "/bin"),
        ]);
        let Decision::Run(spawn) = decide("docs", &launch, data.path()) else {
            panic!("a server to start");
        };
        assert_eq!(spawn.program, Path::new("/fake/docs-server"));
        assert_eq!(spawn.args, [OsString::from("--root"), "/notes".into()]);
        assert_eq!(
            spawn.env.get(OsStr::new("DOCS_TOKEN")),
            Some(&"t0ken".into())
        );
        assert_eq!(spawn.env.get(OsStr::new("PATH")), Some(&"/bin".into()));
        // The selector is the launch's, not the server's.
        assert!(!spawn.env.contains_key(OsStr::new("ADE_MCP_ON")));
    }

    #[test]
    fn a_missing_variable_is_named_and_the_server_is_not_started() {
        let data = data_with(SERVERS, Some(RECORD));
        let launch = env(&[("ADE_MCP_ON", &on("docs")), ("DOCS_ROOT", "/notes")]);
        assert_eq!(
            decide("docs", &launch, data.path()),
            Decision::NoTools(NoToolsReason::MissingVariable("DOCS_TOKEN".into()))
        );
    }

    #[test]
    fn a_remote_server_is_relayed_with_its_headers_from_the_named_variables() {
        let data = data_with(SERVERS, Some(RECORD));
        let launch = env(&[("ADE_MCP_ON", &on("remote")), ("REMOTE_TOKEN", "abc")]);
        assert_eq!(
            decide("remote", &launch, data.path()),
            Decision::Relay(relay::RelayPlan {
                url: "https://mcp.example.com/mcp".into(),
                headers: vec![("Authorization".into(), "Bearer abc".into())],
            })
        );
    }

    #[test]
    fn an_oauth_server_and_an_unknown_one_are_not_served() {
        let data = data_with(SERVERS, Some(RECORD));
        let launch = env(&[("ADE_MCP_ON", &on("signed,nothing"))]);
        assert_eq!(
            decide("signed", &launch, data.path()),
            Decision::NoTools(NoToolsReason::OAuthServer)
        );
        assert_eq!(
            decide("nothing", &launch, data.path()),
            Decision::NoTools(NoToolsReason::UnknownServer)
        );
        assert_eq!(
            decide("../x", &launch, data.path()),
            Decision::NoTools(NoToolsReason::BadName)
        );
    }

    #[test]
    fn expansion_keeps_text_without_a_complete_reference() {
        let launch = env(&[("A", "1")]);
        assert_eq!(expand("x${A}y${A}", &launch).unwrap(), "x1y1");
        assert_eq!(expand("${A", &launch).unwrap(), "${A");
        assert_eq!(expand("${B}", &launch), Err("B".to_owned()));
        assert_eq!(expand("$A", &launch).unwrap(), "$A");
    }
}
