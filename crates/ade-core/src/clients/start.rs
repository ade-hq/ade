//! Finding a client on Windows and starting the one npm installed (accounts.md 2.1). npm puts a
//! command file on PATH, and `cmd.exe`, which runs it, takes no quote in an argument. So ADE starts
//! what the command file would: Node on the package's script, or the package's own program. The
//! folder Qwen Code's own installer makes is started the same way.
//!
//! The command file stays the program that ADE stores, shows and compares. Only `expand`, called
//! right before a process starts, puts the other one in its place.

use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use ade_platform::{
    Environment, HostOs, LaunchSpec, Platform, PlatformError, host_os, is_runnable_file,
    portable::win_cmdline::{MAX_COMMAND_LINE, command_line},
};
use serde_json::Value;

use super::WindowsInstall;
use crate::wire::agents::AccountClient;

const MANIFEST_LIMIT: u64 = 64 * 1024;
/// More than a `#!` line needs.
const HEAD_LIMIT: u64 = 256;

/// Why an npm client that was found cannot start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    /// No `node.exe` beside the command file or on PATH.
    Node,
    /// The package lacks its manifest or the file it starts, or that file is not a program: Claude
    /// Code's is a short text until the package's install script has run.
    Package,
}

impl From<Problem> for PlatformError {
    fn from(problem: Problem) -> Self {
        let (what, detail) = match problem {
            Problem::Node => ("Node.js", "the client's npm package needs node.exe on PATH"),
            Problem::Package => ("npm package", "the client's npm package is incomplete"),
        };
        PlatformError::NotFound {
            what,
            detail: detail.into(),
        }
    }
}

/// What the package names for the client's command.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Program(PathBuf),
    Script {
        node_args: Vec<OsString>,
        path: PathBuf,
    },
}

/// The client's program. `Err` holds the file that was found but cannot start, if there is one.
/// Linux and macOS take the first one on PATH; Windows also looks in the vendor's own folder,
/// because a program there is preferred to a command file on PATH.
pub(crate) fn find(
    platform: &Platform,
    client: AccountClient,
    env: &Environment,
) -> Result<PathBuf, Option<PathBuf>> {
    let name = OsStr::new(client.program());
    if host_os() != HostOs::Windows {
        return platform.shells.resolve_program(name, env).map_err(|_| None);
    }
    choose(
        client,
        &platform.shells.find_programs(name, env),
        vendor_place(client, platform.paths.home(), env)
            .filter(|path| is_runnable_file(path))
            .as_deref(),
        &|| node_on_path(platform, env),
    )
}

/// A program named for a terminal. On Windows a client's name follows the client's rule.
pub(crate) fn find_name(
    platform: &Platform,
    name: &OsStr,
    env: &Environment,
) -> Result<PathBuf, PlatformError> {
    let client = AccountClient::REGISTERED
        .into_iter()
        .find(|client| host_os() == HostOs::Windows && name == client.program());
    match client {
        Some(client) => find(platform, client, env).map_err(|_| PlatformError::NotFound {
            what: "executable",
            detail: "the client is not on PATH or cannot start".into(),
        }),
        None => platform.shells.resolve_program(name, env),
    }
}

/// Where the vendor's own script puts the program (ADE-88 section 5).
pub(crate) fn vendor_place(
    client: AccountClient,
    home: &Path,
    env: &Environment,
) -> Option<PathBuf> {
    if host_os() != HostOs::Windows {
        return Some(home.join(".local").join("bin").join(client.program()));
    }
    let (mut path, parts) = match client.definition().windows_install {
        WindowsInstall::UserHome(parts) => (home.to_owned(), parts),
        WindowsInstall::LocalAppData(parts) => (
            env.get(OsStr::new("LOCALAPPDATA"))
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())?,
            parts,
        ),
    };
    path.extend(parts);
    Some(path)
}

pub(crate) fn opencode_candidates(
    platform: &Platform,
    env: &Environment,
) -> impl Iterator<Item = PathBuf> {
    let client = AccountClient::OpenCode2;
    let named = find(platform, client, env).ok();
    let vendor = vendor_place(client, platform.paths.home(), env)
        .filter(|path| named.as_ref() != Some(path) && is_runnable_file(path));
    let alias = platform
        .shells
        .resolve_program(OsStr::new("opencode"), env)
        .ok();
    [named, vendor, alias].into_iter().flatten()
}

/// `found` in PATH's order and the vendor's file, if it exists: a program on PATH, the vendor's
/// program, a command file on PATH that can start, the vendor's command file.
fn choose(
    client: AccountClient,
    found: &[PathBuf],
    vendor: Option<&Path>,
    node: &dyn Fn() -> Option<PathBuf>,
) -> Result<PathBuf, Option<PathBuf>> {
    let on_path = || found.iter().map(PathBuf::as_path);
    let starts = |file: &Path| {
        client.definition().npm_package.is_none()
            // Qwen Code's own installer writes a command file too.
            || vendor.is_some_and(|own| own.as_os_str().eq_ignore_ascii_case(file))
            || matches!(start(client, file, node), Ok(Some(_)))
    };
    on_path()
        .find(|&file| !is_command_file(file))
        .or_else(|| vendor.filter(|&file| !is_command_file(file)))
        .or_else(|| on_path().find(|&file| starts(file)))
        .or(vendor)
        .map(Path::to_owned)
        .ok_or_else(|| found.first().cloned())
}

/// `spec` as the platform starts it: a client's npm command file becomes what it would run.
/// Everything else is unchanged, and a command file without its package still runs in `cmd.exe`.
pub(crate) fn expand<'a>(
    platform: &Platform,
    spec: &'a LaunchSpec,
) -> Result<Cow<'a, LaunchSpec>, PlatformError> {
    if host_os() != HostOs::Windows || !is_command_file(&spec.program) {
        return Ok(Cow::Borrowed(spec));
    }
    let Some(client) = AccountClient::from_program(&spec.program) else {
        return Ok(Cow::Borrowed(spec));
    };
    let node = || node_on_path(platform, &spec.env);
    let Some((program, args)) = start(client, &spec.program, &node)? else {
        return Ok(Cow::Borrowed(spec));
    };
    let launcher = &spec.program;
    let own = standalone(client, launcher).map(|_| launcher.clone());
    let mut spec = spec.clone();
    if let Some(launcher) = own {
        // The command file sets it, and Qwen Code restarts itself with it after an update.
        spec.env.set("QWEN_CODE_LAUNCHER_PATH", launcher);
    }
    spec.program = program;
    spec.args.splice(0..0, args);
    Ok(Cow::Owned(spec))
}

/// The program and first arguments that `launcher` stands for. `None`: no package beside it, so it
/// is not npm's, and not in the folder of Qwen Code's own installer.
fn start(
    client: AccountClient,
    launcher: &Path,
    node: &dyn Fn() -> Option<PathBuf>,
) -> Result<Option<(PathBuf, Vec<OsString>)>, Problem> {
    Ok(match target(client, launcher)? {
        None => standalone(client, launcher).map(|(node, script)| (node, vec![script.into()])),
        Some(Target::Program(program)) => Some((program, Vec::new())),
        Some(Target::Script {
            node_args: mut args,
            path,
        }) => {
            // npm's command file asks in the same order.
            let beside = launcher.with_file_name("node.exe");
            let program = if beside.is_file() {
                beside
            } else {
                node().ok_or(Problem::Node)?
            };
            args.push(path.into());
            Some((program, args))
        }
    })
}

/// Node and the script in the folder of Qwen Code's own installer, for its command file
/// `bin\qwen.cmd` (`writeShims` of its `scripts/create-standalone-package.js`, 0.29.9).
fn standalone(client: AccountClient, launcher: &Path) -> Option<(PathBuf, PathBuf)> {
    let bin = launcher
        .parent()
        .filter(|_| client == AccountClient::QwenCode)?;
    let root = bin.parent().filter(|_| {
        bin.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    })?;
    let node = root.join("node").join("node.exe");
    let script = root.join("lib").join("cli-entry.js");
    (node.is_file() && script.is_file()).then_some((node, script))
}

/// The script Node runs for the command file `launcher` of `client`.
pub(crate) fn script(client: AccountClient, launcher: &Path) -> Option<PathBuf> {
    match target(client, launcher) {
        Ok(Some(Target::Script { path, .. })) => Some(path),
        _ => None,
    }
}

/// npm's global folder holds the command files and, beside them, `node_modules` with the packages.
fn target(client: AccountClient, launcher: &Path) -> Result<Option<Target>, Problem> {
    let Some((name, folder)) = client.definition().npm_package.zip(launcher.parent()) else {
        return Ok(None);
    };
    let mut package = folder.join("node_modules");
    package.extend(name.split('/'));
    if !package.is_dir() {
        return Ok(None);
    }
    let path = manifest(&package)
        .filter(|manifest| manifest.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|manifest| {
            let file = manifest.get("bin")?.get(client.program())?.as_str()?;
            inside(&package, file)
        })
        .ok_or(Problem::Package)?;
    let mut head = Vec::new();
    File::open(&path)
        .and_then(|file| file.take(HEAD_LIMIT).read_to_end(&mut head))
        .map_err(|_| Problem::Package)?;
    if head.starts_with(b"MZ") {
        return Ok(Some(Target::Program(path)));
    }
    let node_args = node_args(&head).ok_or(Problem::Package)?;
    Ok(Some(Target::Script { node_args, path }))
}

/// A package's `package.json`.
pub(crate) fn manifest(package: &Path) -> Option<Value> {
    let mut bytes = Vec::new();
    File::open(package.join("package.json"))
        .ok()?
        .take(MANIFEST_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// `file` of the manifest below `package`, never outside it.
fn inside(package: &Path, file: &str) -> Option<PathBuf> {
    let mut path = package.to_owned();
    for part in file.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part if part.contains(':') => return None,
            part => path.push(part),
        }
    }
    Some(path)
}

/// Node's own arguments in the `#!` line of a script that Node runs, as npm reads it.
fn node_args(head: &[u8]) -> Option<Vec<OsString>> {
    let line = head
        .strip_prefix(b"#!")?
        .split(|byte| *byte == b'\n')
        .next()?;
    let mut words = std::str::from_utf8(line)
        .ok()?
        .split_whitespace()
        .skip_while(|word| word.ends_with("/env") || *word == "-S");
    let program = words.next()?;
    (program.rsplit('/').next() == Some("node")).then(|| words.map(Into::into).collect())
}

/// By its full name, because a version manager can put a command file `node.cmd` on PATH.
fn node_on_path(platform: &Platform, env: &Environment) -> Option<PathBuf> {
    platform
        .shells
        .resolve_program(OsStr::new("node.exe"), env)
        .ok()
}

/// Whether this launch still goes through `cmd.exe`, which takes no quote or line break in an
/// argument.
pub(crate) fn through_cmd(platform: &Platform, spec: &LaunchSpec) -> bool {
    host_os() == HostOs::Windows
        && expand(platform, spec).map_or(true, |spec| is_command_file(&spec.program))
}

/// Whether Windows takes this launch as one command line with `spare` UTF-16 units left. The line
/// is the spawner's own, so this can be asked on every system.
pub(crate) fn fits_windows_line(platform: &Platform, spec: &LaunchSpec, spare: usize) -> bool {
    let units = |text: &OsStr| -> Vec<u16> { text.to_string_lossy().encode_utf16().collect() };
    expand(platform, spec).is_ok_and(|spec| {
        let args: Vec<_> = spec.args.iter().map(|arg| units(arg)).collect();
        let args: Vec<_> = args.iter().map(Vec::as_slice).collect();
        let program = units(spec.program.as_os_str());
        command_line(&program, &args, &units(OsStr::new("cmd.exe")))
            .is_ok_and(|built| built.line.len() + spare < MAX_COMMAND_LINE)
    })
}

/// A file Windows runs in `cmd.exe`.
pub(crate) fn is_command_file(program: &Path) -> bool {
    program
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

#[cfg(test)]
#[path = "start_tests.rs"]
pub(crate) mod tests;
