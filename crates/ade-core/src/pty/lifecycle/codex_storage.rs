use std::{
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
};

use ade_platform::{LaunchSpec, Platform};
use serde_json::json;

use crate::wire::common::ErrorCode;

use super::{Failure, Result, error, worktree_sandbox::codex_config};

const LINK_NAMES: [&str; 3] = ["sessions", "archived_sessions", "thread-writer-locks"];
const SQLITE_SETTING: &str = "sqlite_home";
const SQLITE_ENV: &str = "CODEX_SQLITE_HOME";

fn refused(reason: &str, storage: &str, detail: String) -> Failure {
    error(
        ErrorCode::SpawnFailed,
        format!("{detail} Start the agent with --sandbox off or on another account."),
        false,
        json!({
            "platform_code": "sandbox_setup_failed",
            "what": "codex_sandbox_storage",
            "reason": reason,
            "storage": storage,
        }),
    )
}

fn missing(name: &str) -> Failure {
    refused(
        "missing",
        name,
        format!("The folder “{name}” that this account links to is not on the disk."),
    )
}

fn other_place(name: &str) -> Failure {
    refused(
        "other_place",
        name,
        format!("This account keeps “{name}” outside ~/.codex, where the sandbox gives no access."),
    )
}

fn not_writable(name: &str) -> Failure {
    refused(
        "not_writable",
        name,
        format!("The folder “{name}” cannot be written to."),
    )
}

/// Writable mounts for a Codex home ADE did not create.
pub(super) fn linked_grants(
    platform: &Platform,
    home: &Path,
    spec: &LaunchSpec,
) -> Result<Vec<PathBuf>> {
    let default_home = platform.paths.home().join(".codex");
    let mut grants = Vec::new();
    for name in LINK_NAMES {
        let link = home.join(name);
        let metadata = match link.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(not_writable(name)),
        };
        if metadata.is_dir() {
            continue;
        }
        if !metadata.is_symlink() {
            return Err(not_writable(name));
        }
        let target_error = |err: io::Error| match err.kind() {
            io::ErrorKind::NotFound => missing(name),
            io::ErrorKind::PermissionDenied => not_writable(name),
            _ => other_place(name),
        };
        let target = link.canonicalize().map_err(target_error)?;
        if target != default_home.join(name) {
            return Err(other_place(name));
        }
        if !target.symlink_metadata().map_err(target_error)?.is_dir()
            || !platform.sandbox.writable_directory(&target)
        {
            return Err(not_writable(name));
        }
        grants.push(target);
    }
    if !grants.is_empty() {
        check_sqlite(platform, home, &grants, spec)?;
    }
    Ok(grants)
}

fn check_sqlite(
    platform: &Platform,
    home: &Path,
    grants: &[PathBuf],
    spec: &LaunchSpec,
) -> Result<()> {
    let config = codex_config(home).ok().flatten();
    let setting = config
        .as_ref()
        .and_then(|config| config.get(SQLITE_SETTING));
    let inherited = spec.env.get(OsStr::new(SQLITE_ENV));
    let (name, path, relative_to) = if let Some(setting) = setting {
        let Some(path) = setting.as_str().filter(|path| !path.is_empty()) else {
            return Ok(());
        };
        (SQLITE_SETTING, Path::new(path), home)
    } else if let Some(path) = inherited.filter(|path| !path.is_empty()) {
        (SQLITE_ENV, Path::new(path), spec.cwd.as_path())
    } else {
        return Ok(());
    };
    let path = match path.strip_prefix("~") {
        Ok(suffix) => platform.paths.home().join(suffix),
        Err(_) => relative_to.join(path),
    };
    // Codex normalizes the absolute setting before following filesystem links.
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            part => normalized.push(part),
        }
    }
    let Ok(path) = platform.paths.canonicalize(&normalized) else {
        return Ok(());
    };
    if [home, &spec.cwd]
        .into_iter()
        .chain(grants.iter().map(PathBuf::as_path))
        .any(|root| path.as_path().starts_with(root))
    {
        return Ok(());
    }
    Err(refused(
        "setting",
        name,
        format!(
            "Codex keeps its database elsewhere (setting {name}), where the sandbox gives no access."
        ),
    ))
}
