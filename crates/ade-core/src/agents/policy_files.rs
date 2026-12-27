//! Vendor policy layers whose presence prevents proving the settings of a launch.

use std::{
    ffi::OsStr,
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use ade_platform::{Environment, HostOs, host_os, system_config_paths};

pub(crate) const CODEX_INCLUDE: &str = "include";
pub(crate) const CODEX_UNIX_CONFIG: &str = "/etc/codex/config.toml";
const CLAUDE_REGISTRY_KEY: &str = r"SOFTWARE\Policies\ClaudeCode";

pub(crate) fn codex_system_layers(env: &Environment) -> Vec<PathBuf> {
    let mut files = system_config_paths(
        env,
        &[
            CODEX_UNIX_CONFIG,
            "/etc/codex/requirements.toml",
            "/etc/codex/managed_config.toml",
        ],
        &[],
        &[
            r"OpenAI\Codex\config.toml",
            r"OpenAI\Codex\requirements.toml",
        ],
    );
    files.extend(codex_preferences(host_os(), policy_user(env)));
    files
}

pub(crate) fn codex_home_layers(home: &Path, os: HostOs) -> Result<Vec<PathBuf>, PathBuf> {
    let mut files = vec![home.join("cloud-config-bundle-cache.json")];
    if os == HostOs::Windows {
        files.push(home.join("managed_config.toml"));
    }
    let entries = match fs::read_dir(home) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(files),
        entries => entries.map_err(|_| home.to_path_buf())?,
    };
    for entry in entries {
        let entry = entry.map_err(|_| home.to_path_buf())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("managed-config-") && name.ends_with(".json") {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

pub(crate) fn codex_preferences(os: HostOs, user: Option<&OsStr>) -> Vec<PathBuf> {
    preferences(os, user, "com.openai.codex.plist")
}

pub(crate) fn claude_preferences(os: HostOs, user: Option<&OsStr>) -> Vec<PathBuf> {
    preferences(os, user, "com.anthropic.claudecode.plist")
}

pub(crate) fn claude_registry_policy() -> Option<&'static Path> {
    ade_platform::policy_value_exists(CLAUDE_REGISTRY_KEY, "Settings")
        .then(|| Path::new(CLAUDE_REGISTRY_KEY))
}

pub(crate) fn policy_user(env: &Environment) -> Option<&OsStr> {
    ["USER", "LOGNAME"]
        .into_iter()
        .filter_map(|name| env.get(OsStr::new(name)))
        .find(|user| !user.is_empty())
        .or_else(|| {
            env.get(OsStr::new("HOME"))
                .and_then(|home| Path::new(home).file_name())
        })
}

pub(crate) fn policy_file_may_exist(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound)
}

fn preferences(os: HostOs, user: Option<&OsStr>, name: &str) -> Vec<PathBuf> {
    if os != HostOs::Macos {
        return Vec::new();
    }
    let root = Path::new("/Library/Managed Preferences");
    let mut files = vec![root.join(name)];
    if let Some(user) = user.filter(|user| {
        let mut parts = Path::new(user).components();
        matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
    }) {
        files.push(root.join(user).join(name));
    }
    files
}
