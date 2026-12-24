//! Workspace trust for ADE role launches. The caller supplies a registered checkout root.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use ade_platform::{HostOs, LaunchSpec, Paths, host_os, open_regular_nofollow};
use serde_json::{Value, json, value::RawValue};
use toml_edit::{InlineTable, Value as TomlValue};
use uuid::Uuid;

use super::{antigravity::agy_home, claude::LaunchPlan};
use crate::{homes::jsonc, wire::agents::AccountClient};

pub(crate) const QWEN_TRUST_FILE: &str = "qwen-trusted-folders.json";
const QWEN_TRUST_PATH: &str = "QWEN_CODE_TRUSTED_FOLDERS_PATH";
const CLAUDE_TRUST_KEY: &str = "hasTrustDialogAccepted";
pub(crate) static CLAUDE_WRITE: Mutex<()> = Mutex::new(());

pub(crate) fn prepare(
    paths: &dyn Paths,
    plan: &mut LaunchPlan,
    spec: &mut LaunchSpec,
    generation_dir: &Path,
    project: &Path,
) -> io::Result<()> {
    match plan.generation.binding.client {
        AccountClient::ClaudeCode => {
            let home = configured_path(spec, "CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| paths.home().to_owned());
            trust_claude(paths, &home.join(".claude.json"), project, &spec.cwd)
        }
        AccountClient::Codex => trust_codex(spec, paths.home(), project),
        AccountClient::QwenCode => trust_qwen(plan, spec, paths.home(), generation_dir),
        AccountClient::Antigravity => trust_antigravity(plan, paths.home(), &spec.cwd),
        AccountClient::OpenCode2 => Ok(()),
    }
}

pub(crate) fn claude_trusted(paths: &dyn Paths, spec: &LaunchSpec, project: &Path) -> bool {
    let home =
        configured_path(spec, "CLAUDE_CONFIG_DIR").unwrap_or_else(|| paths.home().to_owned());
    read_claude(&home.join(".claude.json"))
        .ok()
        .and_then(|(text, _)| jsonc::parse(text?.as_bytes()))
        .and_then(|value| value["projects"].as_object().cloned())
        .is_some_and(|entries| {
            entries.iter().any(|(path, entry)| {
                (same_folder(Path::new(path), &spec.cwd) || same_folder(Path::new(path), project))
                    && entry[CLAUDE_TRUST_KEY] == true
            })
        })
}

fn configured_path(spec: &LaunchSpec, name: &str) -> Option<PathBuf> {
    spec.env
        .get(OsStr::new(name))
        .filter(|path| !path.is_empty())
        .map(|path| spec.cwd.join(path))
}

pub(crate) fn trust_codex(
    spec: &mut LaunchSpec,
    owner_home: &Path,
    project: &Path,
) -> io::Result<()> {
    let home = configured_path(spec, "CODEX_HOME").unwrap_or_else(|| owner_home.join(".codex"));
    let config = match fs::read_to_string(home.join("config.toml")) {
        Ok(text) => toml::from_str::<toml::Table>(&text).map_err(|_| invalid_config())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(error),
    };
    if let Some(projects) = config.get("projects") {
        let projects = projects.as_table().ok_or_else(invalid_config)?;
        if projects.iter().any(|(key, entry)| {
            entry.get("trust_level").is_some()
                && (same_folder(Path::new(key), &spec.cwd) || same_folder(Path::new(key), project))
        }) {
            return Ok(());
        }
    }

    // Use a table value. The dotted-override parser splits inside quoted path
    // keys on Codex 0.175, including the dot in ADE's .worktrees folder.
    let mut entry = InlineTable::new();
    entry.insert("trust_level", TomlValue::from("trusted"));
    let mut projects = InlineTable::new();
    let mut key = folder_key(&spec.cwd)?;
    if host_os() == HostOs::Windows {
        key.make_ascii_lowercase();
    }
    projects.insert(&key, TomlValue::InlineTable(entry));
    spec.args
        .splice(0..0, ["-c".into(), format!("projects={projects}").into()]);
    Ok(())
}

fn trust_qwen(
    plan: &mut LaunchPlan,
    spec: &mut LaunchSpec,
    owner_home: &Path,
    generation_dir: &Path,
) -> io::Result<()> {
    let home = configured_path(spec, "QWEN_HOME").unwrap_or_else(|| owner_home.join(".qwen"));
    let source =
        configured_path(spec, QWEN_TRUST_PATH).unwrap_or_else(|| home.join("trustedFolders.json"));
    let mut existing = read_json(&source)?;
    let entries = existing.as_object_mut().ok_or_else(invalid_config)?;
    if entries.iter().any(|(key, level)| {
        let path = Path::new(key);
        same_folder(path, &spec.cwd)
            || (level == "DO_NOT_TRUST" && spec.cwd.ancestors().any(|dir| same_folder(path, dir)))
    }) {
        return Ok(());
    }
    entries.insert(folder_key(&spec.cwd)?, json!("TRUST_FOLDER"));
    let relative = PathBuf::from(QWEN_TRUST_FILE);
    spec.env
        .set(QWEN_TRUST_PATH, generation_dir.join(&relative));
    plan.files.push((relative, existing));
    Ok(())
}

fn trust_antigravity(plan: &mut LaunchPlan, owner_home: &Path, cwd: &Path) -> io::Result<()> {
    // Older clients do not get ADE's per-launch --settings file.
    let settings = plan.settings.as_mut().ok_or_else(invalid_config)?;
    let owner = read_json(&agy_home(owner_home).join("settings.json"))?;
    let mut entries = match owner.get("trustedWorkspaces") {
        Some(value) => value.as_array().ok_or_else(invalid_config)?.clone(),
        None => Vec::new(),
    };
    if entries
        .iter()
        .filter_map(Value::as_str)
        .any(|entry| same_folder(Path::new(entry), cwd))
    {
        return Ok(());
    }
    entries.push(json!(folder_key(cwd)?));
    settings["trustedWorkspaces"] = Value::Array(entries);
    Ok(())
}

fn read_json(path: &Path) -> io::Result<Value> {
    match fs::read(path) {
        Ok(bytes) => jsonc::parse(&bytes).ok_or_else(invalid_config),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(json!({})),
        Err(error) => Err(error),
    }
}

fn folder_key(path: &Path) -> io::Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(invalid_config)
}

pub(super) fn same_folder(saved: &Path, folder: &Path) -> bool {
    saved.is_absolute()
        && if host_os() == HostOs::Windows {
            saved
                .to_string_lossy()
                .replace('\\', "/")
                .eq_ignore_ascii_case(&folder.to_string_lossy().replace('\\', "/"))
        } else {
            saved == folder
        }
}

fn invalid_config() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unreadable folder trust settings",
    )
}

fn trust_claude(paths: &dyn Paths, file: &Path, project: &Path, cwd: &Path) -> io::Result<()> {
    let _write = CLAUDE_WRITE
        .lock()
        .map_err(|_| io::Error::other("Claude Code trust lock unavailable"))?;
    let root = folder_key(project)?;
    let checkout = folder_key(cwd)?;
    let mut keys = vec![root.as_str()];
    if checkout != root {
        // Current Claude releases use the main checkout for worktrees. Older clients
        // can look up the worktree separately.
        keys.push(&checkout);
    }
    for _ in 0..2 {
        let (before, permissions) = read_claude(file)?;
        let Some(after) = claude_entry(before.as_deref().unwrap_or("{}\n"), &keys)? else {
            return Ok(());
        };
        let temporary = file.with_file_name(format!(".ade-claude-{}.tmp", Uuid::now_v7()));
        let changed: io::Result<bool> = (|| {
            let mut handle = paths
                .create_private_file(&temporary)
                .map_err(io::Error::other)?;
            handle.write_all(after.as_bytes())?;
            if let Some(permissions) = permissions {
                handle.set_permissions(permissions)?;
            }
            handle.sync_all()?;
            drop(handle);
            // Other ADE launches are serialized above. Re-read because an interactive
            // Claude session can save between our read and replacement.
            if read_claude(file)?.0 != before {
                return Ok(false);
            }
            fs::rename(&temporary, file)?;
            Ok(true)
        })();
        if matches!(changed, Ok(true)) {
            return Ok(());
        }
        let _ = fs::remove_file(temporary);
        changed?;
    }
    Err(io::Error::other(
        "Claude Code settings changed during launch",
    ))
}

fn read_claude(file: &Path) -> io::Result<(Option<String>, Option<fs::Permissions>)> {
    match open_regular_nofollow(file) {
        Ok(mut file) => {
            let permissions = file.metadata()?.permissions();
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            Ok((Some(text), Some(permissions)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((None, None)),
        Err(error) => Err(error),
    }
}

type Members<'a> = BTreeMap<String, &'a RawValue>;

fn object(text: &str) -> io::Result<Members<'_>> {
    if !text.trim_start().starts_with('{') {
        return Err(invalid_config());
    }
    serde_json::from_str(text).map_err(|_| invalid_config())
}

fn claude_entry(text: &str, keys: &[&str]) -> io::Result<Option<String>> {
    let top = object(text)?;
    let projects = top.get("projects").map(|value| value.get());
    let mut updated = projects.unwrap_or("{}").to_owned();
    // A stored decision on either spelling must not be overridden through the other.
    let members = object(&updated)?;
    for key in keys {
        if let Some(project) = members.get(*key)
            && let Some(decision) = object(project.get())?.get(CLAUDE_TRUST_KEY)
            && decision.get() != "true"
        {
            return Ok(None);
        }
    }
    for key in keys {
        let members = object(&updated)?;
        if let Some(project) = members.get(*key).map(|value| value.get()) {
            if !object(project)?.contains_key(CLAUDE_TRUST_KEY) {
                let range = span(&updated, project);
                let replacement = insert_member(project, CLAUDE_TRUST_KEY, "true");
                updated.replace_range(range, &replacement);
            }
        } else {
            let entry = insert_member("{}", CLAUDE_TRUST_KEY, "true");
            updated = insert_member(&updated, key, &entry);
        }
    }
    match projects {
        Some(projects) if projects == updated => Ok(None),
        Some(projects) => {
            let mut result = text.to_owned();
            result.replace_range(span(text, projects), &updated);
            Ok(Some(result))
        }
        None => Ok(Some(insert_member(text, "projects", &updated))),
    }
}

fn span(text: &str, value: &str) -> std::ops::Range<usize> {
    // RawValue borrows a slice of the original input.
    let start = value.as_ptr() as usize - text.as_ptr() as usize;
    start..start + value.len()
}

fn insert_member(text: &str, key: &str, value: &str) -> String {
    let open = text.find('{').expect("validated object");
    let close = text.rfind('}').expect("validated object");
    let body = &text[open + 1..close];
    let end = open + 1 + body.trim_end().len();
    let key = json!(key);
    let prefix = if body.trim().is_empty() { "" } else { "," };
    let opening_space = &body[..body.len() - body.trim_start().len()];
    let spacing = if prefix.is_empty() { "" } else { opening_space };
    format!(
        "{}{prefix}{spacing}{key}: {value}{}",
        &text[..end],
        &text[end..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_edit_preserves_existing_values_and_escaped_checkout_keys() {
        let folder = "/src/a \"quoted\" project";
        let original = r#"{"projects":{"/src/a \"quoted\" project":{"count":2}},"theme":"dark"}"#;
        let updated = claude_entry(original, &[folder]).unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&updated).unwrap(),
            json!({"projects":{folder:{"count":2,"hasTrustDialogAccepted":true}},"theme":"dark"})
        );
        assert!(claude_entry(&updated, &[folder]).unwrap().is_none());

        let declined =
            r#"{"projects":{"/src/a \"quoted\" project":{"hasTrustDialogAccepted":false}}}"#;
        assert!(
            claude_entry(declined, &[folder, "/worktrees/branch"])
                .unwrap()
                .is_none()
        );
    }
}
