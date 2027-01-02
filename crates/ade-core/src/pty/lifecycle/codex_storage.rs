use std::{
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
};

use ade_platform::{LaunchSpec, Platform, is_link};
use serde_json::json;

use crate::{
    accounts::{CODEX_SQLITE_VARIABLE, codex::linked_directory},
    wire::common::ErrorCode,
};

use super::{Failure, Result, error, worktree_sandbox::codex_config};

const LINK_NAMES: [&str; 3] = ["sessions", "archived_sessions", "thread-writer-locks"];
const SQLITE_SETTING: &str = "sqlite_home";

pub(super) struct LinkedStorage {
    pub directories: Vec<PathBuf>,
    pub sqlite_override: Option<String>,
}

fn refused(reason: &str, storage: &str, detail: String) -> Failure {
    error(
        ErrorCode::SpawnFailed,
        &format!("{detail} Start the agent with --sandbox off or on another account."),
        false,
        json!({
            "platform_code": "sandbox_launch_failed",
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
) -> Result<LinkedStorage> {
    let default_home = platform.paths.home().join(".codex");
    let mut grants = Vec::new();
    for name in LINK_NAMES {
        let link = home.join(name);
        let metadata = match link.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(not_writable(name)),
        };
        if !is_link(&metadata) {
            if metadata.is_dir() {
                continue;
            }
            return Err(not_writable(name));
        }
        let target =
            linked_directory(platform.paths.as_ref(), home, name).map_err(|err| {
                match err.kind() {
                    io::ErrorKind::NotFound => missing(name),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory => {
                        not_writable(name)
                    }
                    _ => other_place(name),
                }
            })?;
        if !platform.sandbox.writable_directory(&target) {
            return Err(not_writable(name));
        }
        grants.push(target);
    }
    let sqlite_override = check_sqlite(platform, home, &default_home, &grants, spec)?;
    Ok(LinkedStorage {
        directories: grants,
        sqlite_override,
    })
}

fn check_sqlite(
    platform: &Platform,
    home: &Path,
    default_home: &Path,
    grants: &[PathBuf],
    spec: &LaunchSpec,
) -> Result<Option<String>> {
    let config = codex_config(home).ok().flatten();
    let setting = config
        .as_ref()
        .and_then(|config| config.get(SQLITE_SETTING));
    let inherited = spec.env.get(OsStr::new(CODEX_SQLITE_VARIABLE));
    let (name, path, relative_to) = if let Some(setting) = setting {
        let Some(path) = setting.as_str().filter(|path| !path.is_empty()) else {
            return Ok(None);
        };
        (SQLITE_SETTING, Path::new(path), home)
    } else if let Some(path) = inherited.filter(|path| !path.is_empty()) {
        (CODEX_SQLITE_VARIABLE, Path::new(path), spec.cwd.as_path())
    } else {
        return Ok(None);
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
        return Ok(None);
    };
    if [home, &spec.cwd]
        .into_iter()
        .chain(grants.iter().map(PathBuf::as_path))
        .any(|root| path.as_path().starts_with(root))
    {
        return Ok(None);
    }
    let outside = || {
        refused(
            "setting",
            name,
            format!(
                "Codex keeps its database elsewhere (setting {name}), where the sandbox gives no access."
            ),
        )
    };
    let is_default = default_home
        .parent()
        .and_then(|owner| platform.paths.canonicalize(owner).ok())
        .is_some_and(|owner| path.as_path() == owner.as_path().join(".codex"));
    if !is_default {
        return Err(outside());
    }
    // The CLI override wins over both config.toml and the environment fallback.
    let home = home.to_str().ok_or_else(outside)?;
    Ok(Some(format!(
        "{SQLITE_SETTING}={}",
        toml::Value::String(home.into())
    )))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ade_platform::{Environment, HostOs, PlatformConfig, fixture_fs::link_directory, host_os};

    use super::*;

    fn aliased_owner() -> (tempfile::TempDir, Platform, PathBuf, PathBuf, LaunchSpec) {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let mut platform = ade_platform::native(PlatformConfig {
            root_override: Some(root.clone()),
            instance_suffix: Some("codexstorage".into()),
            ..PlatformConfig::default()
        })
        .unwrap();
        platform.paths = ade_platform::fake::test_paths(&root, "codexstorage").unwrap();
        let owner = root.join("real-home");
        let default = owner.join(".codex");
        let home = owner.join("account");
        fs::create_dir_all(&default).unwrap();
        fs::create_dir_all(&home).unwrap();
        link_directory(&owner, platform.paths.home()).unwrap();
        let cwd = root.join("worktree");
        fs::create_dir(&cwd).unwrap();
        let mut env = Environment::default();
        env.set("HOME", platform.paths.home().as_os_str());
        env.set("CODEX_HOME", home.as_os_str());
        let spec = LaunchSpec {
            program: std::env::current_exe().unwrap(),
            args: Vec::new(),
            cwd,
            env,
            tag: String::new(),
            sandbox: None,
        };
        (scratch, platform, home, default, spec)
    }

    #[test]
    fn linked_codex_storage_resolves_through_an_aliased_user_home() {
        if host_os() != HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test requires Linux worktree sandbox storage policies",
            );
            return;
        }
        let (_scratch, platform, home, default, spec) = aliased_owner();
        let expected = LINK_NAMES.map(|name| default.join(name));
        for (name, target) in LINK_NAMES.into_iter().zip(&expected) {
            fs::create_dir(target).unwrap();
            link_directory(
                &platform.paths.home().join(".codex").join(name),
                &home.join(name),
            )
            .unwrap();
        }
        let grants = linked_grants(&platform, &home, &spec)
            .expect("an aliased user home still owns the three literal Codex folders");
        assert_eq!(grants.directories.as_slice(), &expected);
    }

    #[test]
    fn linked_codex_storage_redirects_sqlite_through_an_aliased_user_home() {
        if host_os() != HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test requires Linux worktree sandbox storage policies",
            );
            return;
        }
        let (_scratch, platform, home, default, mut spec) = aliased_owner();
        // Check the comparison directly so the empty-grants guard cannot mask it.
        spec.env.set(CODEX_SQLITE_VARIABLE, "~/.codex");
        let setting = check_sqlite(
            &platform,
            &home,
            &platform.paths.home().join(".codex"),
            &[],
            &spec,
        )
        .expect("the platform user's .codex can be redirected through an aliased home");
        assert_eq!(
            setting,
            Some(format!(
                "sqlite_home={}",
                toml::Value::String(home.display().to_string())
            ))
        );
        assert!(default.is_dir());
    }

    #[test]
    fn linked_codex_storage_refuses_redirected_default_home_or_folder() {
        if host_os() != HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the test requires Linux worktree sandbox storage policies",
            );
            return;
        }
        for redirected_home in [true, false] {
            let (scratch, platform, home, default, spec) = aliased_owner();
            let foreign = scratch.path().join("elsewhere");
            fs::create_dir_all(foreign.join("sessions")).unwrap();
            if redirected_home {
                fs::remove_dir(&default).unwrap();
                link_directory(&foreign, &default).unwrap();
            } else {
                link_directory(&foreign.join("sessions"), &default.join("sessions")).unwrap();
            }
            link_directory(&default.join("sessions"), &home.join("sessions")).unwrap();
            let error = linked_grants(&platform, &home, &spec).err().unwrap();
            assert_eq!(error.details["reason"], "other_place", "{error:?}");
            assert_eq!(error.details["storage"], "sessions", "{error:?}");
        }
    }
}
