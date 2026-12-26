//! File and environment checks for the route a subscription move would launch.

use std::{
    ffi::OsStr,
    io::{self, ErrorKind},
    path::Path,
};

use ade_platform::Environment;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

use crate::{
    homes::{HomeFs, StdFs, fs::EntryKind, guard::Guard},
    supervisor::Service,
    wire::accounts::AccountClient,
};

use super::{
    launch::{CLAUDE_OVERRIDES, CODEX_OVERRIDES},
    moves::Whose,
};

const CONFIG_LIMIT: u64 = 1024 * 1024;
/// The token of a subscription, which `claude setup-token` makes.
const CLAUDE_TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
const CLAUDE_ROUTE: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
    "CLAUDE_CODE_SKIP_VERTEX_AUTH",
    "CLAUDE_CODE_SKIP_FOUNDRY_AUTH",
];

/// Codex resume prefers thread metadata in the shared state database. Also check the
/// rollout so the file fallback uses the same provider.
pub(crate) fn codex_saved_openai(service: &Service, id: &str) -> bool {
    let Ok(store) = service.ensure_codex_store() else {
        return false;
    };
    let rollout = crate::dialogue::codex::find(&store.join("sessions"), id)
        .ok()
        .flatten()
        .and_then(|path| crate::dialogue::codex::session_meta(&path));
    if !rollout.is_some_and(|meta| meta["id"] == id && meta["model_provider"] == "openai") {
        return false;
    }
    let path = store.join("sqlite/state_5.sqlite");
    match std::fs::symlink_metadata(&path) {
        Err(error) => error.kind() == ErrorKind::NotFound,
        Ok(meta) if meta.is_file() => Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .and_then(|db| {
            db.busy_timeout(std::time::Duration::ZERO)?;
            db.query_row(
                "SELECT model_provider = 'openai' FROM threads WHERE id = ?1",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .optional()
        })
        .is_ok_and(|provider| provider.unwrap_or(true)),
        Ok(_) => false,
    }
}

/// The subscription launch strips these shell overrides before applying the settings
/// checks. No credentials or setting values are retained in the result.
pub(crate) fn subscription_environment(client: AccountClient, env: &mut Environment) {
    let names: &[&str] = match client {
        AccountClient::Codex => CODEX_OVERRIDES,
        AccountClient::ClaudeCode => CLAUDE_OVERRIDES,
        _ => &[],
    };
    for name in names {
        env.remove(OsStr::new(name));
    }
}

pub(super) fn prepare(
    service: &Service,
    client: AccountClient,
    home: &Path,
    cwd: &Path,
    env: &mut Environment,
    codex_openai_thread: bool,
    whose: Whose,
) -> bool {
    let fs = StdFs::new(service.platform.paths.clone());
    let claude_config =
        |root: &Path, file: &str| claude_config(&fs, root, file, whose == Whose::AgentsOwn);
    match client {
        AccountClient::Codex => codex_openai_thread && prepare_codex(&fs, home, cwd, env),
        AccountClient::ClaudeCode => {
            absent(env, CLAUDE_OVERRIDES)
                && absent(env, CLAUDE_ROUTE)
                && claude_config(home, "settings.json")
                && project_ancestors(cwd).all(|root| {
                    claude_config(root, ".claude/settings.json")
                        && claude_config(root, ".claude/settings.local.json")
                })
                && claude_managed(&fs, env, whose == Whose::AgentsOwn)
        }
        AccountClient::QwenCode => crate::agents::qwen::billing_settings(env, cwd, home)
            .iter()
            .all(|path| {
                path.parent()
                    .zip(path.file_name())
                    .is_some_and(|(parent, name)| {
                        json_config(&fs, parent, Path::new(name), qwen_subscription)
                    })
            }),
        AccountClient::Antigravity | AccountClient::OpenCode2 => false,
    }
}

fn prepare_codex(fs: &dyn HomeFs, home: &Path, cwd: &Path, env: &mut Environment) -> bool {
    if !absent(
        env,
        &["OPENAI_BASE_URL", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"],
    ) {
        return false;
    }
    let mut names = Vec::new();
    let canonical_home = fs.canonicalize(home).ok();
    if !codex_config(fs, home, "config.toml", &mut names)
        || !project_ancestors(cwd).all(|root| {
            let dot_codex = root.join(".codex");
            dot_codex == home
                || canonical_home.as_ref().is_some_and(|home| {
                    fs.canonicalize(&dot_codex)
                        .as_ref()
                        .is_ok_and(|dir| dir == home)
                })
                || codex_config(fs, root, ".codex/config.toml", &mut names)
        })
        || (std::env::consts::OS == "linux"
            && !codex_config(fs, Path::new("/etc/codex"), "config.toml", &mut names))
    {
        return false;
    }
    // Only the automatic target spawn uses this environment. Keep the verified
    // subscription route free of a fallback key even if the client reauthenticates.
    env.remove(OsStr::new("OPENAI_API_KEY"));
    for name in names {
        env.remove(OsStr::new(&name));
    }
    true
}

/// Match the default vendor root search, including .git files in linked worktrees.
pub(crate) fn project_ancestors(cwd: &Path) -> impl Iterator<Item = &Path> {
    let root = cwd
        .ancestors()
        .find(|dir| {
            let marker = dir.join(".git");
            std::fs::metadata(&marker)
                .is_ok_and(|meta| !meta.is_dir() || marker.join("HEAD").exists())
        })
        .unwrap_or(cwd);
    cwd.ancestors().take_while(move |dir| dir.starts_with(root))
}

fn absent(env: &Environment, keys: &[&str]) -> bool {
    keys.iter().all(|name| env.get(OsStr::new(name)).is_none())
}

fn config_bytes(fs: &dyn HomeFs, root: &Path, file: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = root.join(file);
    match fs.metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        result => {
            result?;
            let resolved = Guard::new(fs, root)
                .admit(&path)
                .map_err(|_| ErrorKind::InvalidData)?;
            if fs.metadata(&resolved)?.kind != EntryKind::File {
                return Err(ErrorKind::InvalidData.into());
            }
            fs.read(&resolved, CONFIG_LIMIT).map(Some)
        }
    }
}

fn json_config(
    fs: &dyn HomeFs,
    root: &Path,
    file: &Path,
    check: impl FnOnce(&Value) -> bool,
) -> bool {
    match config_bytes(fs, root, file) {
        Ok(None) => true,
        Ok(Some(bytes)) => serde_json::from_slice::<Value>(&bytes)
            .is_ok_and(|value| value.is_object() && check(&value)),
        Err(_) => false,
    }
}

fn codex_config(fs: &dyn HomeFs, root: &Path, file: &str, names: &mut Vec<String>) -> bool {
    let bytes = match config_bytes(fs, root, Path::new(file)) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return true,
        Err(_) => return false,
    };
    let Some(config) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(text).ok())
    else {
        return false;
    };
    let selected = config
        .get("model_provider")
        .is_none_or(|value| value.as_str() == Some("openai"));
    if !selected
        || [
            "profile",
            "openai_base_url",
            "chatgpt_base_url",
            "sqlite_home",
        ]
        .iter()
        .any(|key| config.contains_key(*key))
        || config.get("project_root_markers").is_some_and(|value| {
            !value.as_array().is_some_and(
                |markers| matches!(markers.as_slice(), [marker] if marker.as_str() == Some(".git")),
            )
        })
        || config
            .get("forced_login_method")
            .is_some_and(|value| value.as_str() != Some("chatgpt"))
    {
        return false;
    }
    config.get("model_providers").is_none_or(|providers| {
        providers.as_table().is_some_and(|providers| {
            !providers.contains_key("openai")
                && providers.values().all(|provider| {
                    provider.as_table().is_some_and(|provider| {
                        provider.get("env_key").is_none_or(|name| {
                            provider
                                .get("requires_openai_auth")
                                .is_none_or(|value| value.as_bool() == Some(false))
                                && name.as_str().is_some_and(|name| {
                                    if !name
                                        .bytes()
                                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                                        || name.is_empty()
                                    {
                                        return false;
                                    }
                                    if [
                                        "HOME",
                                        "USERPROFILE",
                                        "PATH",
                                        "CODEX_HOME",
                                        "CODEX_SQLITE_HOME",
                                    ]
                                    .iter()
                                    .any(|key| name.eq_ignore_ascii_case(key))
                                        || name.to_ascii_uppercase().starts_with("ADE_")
                                    {
                                        return false;
                                    }
                                    names.push(name.to_owned());
                                    true
                                })
                        })
                    })
                })
        })
    })
}

/// Whether the settings leave the sign-in of the folder to pay. `token`: the token of a subscription
/// may stand in its place.
fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str, token: bool) -> bool {
    json_config(fs, root, Path::new(file), |settings| {
        settings.get("apiKeyHelper").is_none()
            && settings.get("env").is_none_or(|env| {
                env.as_object().is_some_and(|env| {
                    env.keys().all(|key| {
                        token && key.eq_ignore_ascii_case(CLAUDE_TOKEN)
                            || CLAUDE_OVERRIDES
                                .iter()
                                .chain(CLAUDE_ROUTE)
                                .all(|name| !key.eq_ignore_ascii_case(name))
                    })
                })
            })
    })
}

pub(super) fn claude_api_settings(
    service: &Service,
    home: &Path,
    env: &Environment,
) -> Result<Value, crate::wire::accounts::ModelCatalogError> {
    use crate::wire::accounts::ModelCatalogError::{InvalidCatalog, Unsupported};

    const KEY: &str = "ANTHROPIC_API_KEY";
    let fs = StdFs::new(service.platform.paths.clone());
    let route_override = |name: &str| {
        !name.eq_ignore_ascii_case(KEY)
            && CLAUDE_OVERRIDES
                .iter()
                .chain(CLAUDE_ROUTE)
                .any(|variable| name.eq_ignore_ascii_case(variable))
    };
    if CLAUDE_OVERRIDES
        .iter()
        .chain(CLAUDE_ROUTE)
        .any(|name| route_override(name) && env.get(OsStr::new(name)).is_some())
        || !claude_managed(&fs, env, false)
    {
        return Err(Unsupported);
    }
    let settings: Value = match config_bytes(&fs, home, Path::new("settings.json")) {
        Ok(None) => return Ok(Value::Null),
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_err(|_| InvalidCatalog)?,
        Err(_) => return Err(InvalidCatalog),
    };
    if !settings.is_object()
        || settings.get("apiKeyHelper").is_some()
        || settings.get("env").is_some_and(|value| {
            value.as_object().is_none_or(|vars| {
                vars.keys().any(|name| {
                    route_override(name) || (name.eq_ignore_ascii_case(KEY) && name != KEY)
                }) || vars.get(KEY).is_some_and(|key| !key.is_string())
            })
        })
    {
        return Err(Unsupported);
    }
    Ok(settings)
}

fn claude_managed(fs: &dyn HomeFs, env: &Environment, token: bool) -> bool {
    let root = match std::env::consts::OS {
        "linux" => Path::new("/etc/claude-code").to_owned(),
        "macos" => Path::new("/Library/Application Support/ClaudeCode").to_owned(),
        "windows" => {
            let Some(program_files) = env.get(OsStr::new("ProgramFiles")) else {
                return false;
            };
            Path::new(program_files).join("ClaudeCode")
        }
        _ => return false,
    };
    let drop_ins = root.join("managed-settings.d");
    claude_config(fs, &root, "managed-settings.json", token)
        && match fs.read_dir(&drop_ins) {
            Err(error) => error.kind() == ErrorKind::NotFound,
            Ok(entries) => entries.iter().all(|entry| {
                entry.name.to_str().is_some_and(|name| {
                    name.starts_with('.')
                        || !name.ends_with(".json")
                        || claude_config(fs, &drop_ins, name, token)
                })
            }),
        }
}

fn qwen_subscription(settings: &Value) -> bool {
    let Some(auth) = settings
        .get("security")
        .and_then(|security| security.get("auth"))
    else {
        return true;
    };
    auth.is_object()
        && ["selectedType", "enforcedType"].iter().all(|key| {
            auth.get(key)
                .is_none_or(|value| value.as_str() == Some("qwen-subscription"))
        })
}
