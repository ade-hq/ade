//! Codex `hooks.json` in the homes ADE writes (3.2): ADE's two entries first in their event arrays,
//! so their keys keep group index 0, and the reviewed hooks from the source after them, by the
//! same composer. Also the two records ADE's trust is bound to, and the plugin file read that
//! decides whether ADE may start `codex app-server` in the home.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};

use crate::wire::agents::{CodexDialogueSetup, CodexHookSetupState};

use super::{
    Approval, Client, Feature, ProjectionError, Reason, Scope, TargetId, TargetKind,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::{FILE_LIMIT, sha256_hex},
    project::{Approvals, Payload, Projection, Target},
    rows::{HomeClass, HomeSpec},
};

pub const DESCRIPTION: &str =
    "adehq session binding. Managed by adehq; edits pause adehq's updates to this home.";
/// The two events, as `hooks.json` spells them, and as the app-server protocol and the trust key
/// spell them.
pub const EVENTS: [(&str, &str, &str); 2] = [
    ("SessionStart", "sessionStart", "session_start"),
    (
        "PermissionRequest",
        "permissionRequest",
        "permission_request",
    ),
];
pub const TIMEOUT_SEC: u64 = 5;
const MODE: u32 = 0o644;

/// `<data>/bin/ade-hook`: the stable path the installer points at the current core binary. The
/// hash covers the command string, so a version-dependent path would untrust the hooks.
pub fn forwarder(data: &Path) -> PathBuf {
    data.join("bin").join("ade-hook")
}

/// Kept homes can use the same stable launcher without running a projection.
pub(crate) fn ensure_forwarder(data: &Path, core: &Path) -> std::io::Result<()> {
    super::service::ensure_stable_launcher(data, core, "ade-hook")
}

/// The command of one of ADE's entries: `exec`, so the hook host's shell replaces itself with the
/// forwarder and the forwarder's parent is the Codex process that ran the hook (3.3).
pub fn command(data: &Path, event: &str) -> String {
    format!(
        "exec {} --ade-hook codex_hook {event}",
        ade_platform::quote_hook_argument(&forwarder(data).to_string_lossy())
    )
}

/// ADE's file alone, with no reviewed hooks.
pub fn ade_document(data: &Path) -> Value {
    let hooks: Map<String, Value> = EVENTS
        .iter()
        .map(|(event, _, _)| {
            (
                (*event).to_owned(),
                json!([{ "hooks": [{ "type": "command", "command": command(data, event), "timeout": TIMEOUT_SEC }] }]),
            )
        })
        .collect();
    json!({ "description": DESCRIPTION, "hooks": hooks })
}

/// ADE's entries first, then the groups of the reviewed hooks Rulesync generated, event by event.
pub fn compose(data: &Path, reviewed: Option<&[u8]>) -> Result<Vec<u8>, ProjectionError> {
    let mut document = ade_document(data);
    if let Some(bytes) = reviewed {
        let shape = || ProjectionError::new(Reason::UnexpectedOutput, ".codex/hooks.json");
        let generated = super::jsonc::parse(bytes).ok_or_else(shape)?;
        let Some(Value::Object(events)) = generated.get("hooks") else {
            return Err(shape());
        };
        let ours = document["hooks"]
            .as_object_mut()
            .expect("ADE's document has its hooks");
        for (event, groups) in events {
            let Value::Array(groups) = groups else {
                return Err(shape());
            };
            match ours.get_mut(event) {
                Some(Value::Array(list)) => list.extend(groups.iter().cloned()),
                _ => {
                    ours.insert(event.clone(), Value::Array(groups.clone()));
                }
            }
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&document)
        .map_err(|_| ProjectionError::new(Reason::Io, "hooks.json"))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Puts the composed `hooks.json` into a Codex projection: in place of the reviewed hooks Rulesync
/// generated, or as a new target. Only where ADE writes `hooks.json`: a created home, or an
/// adopted one whose `hooks.json` was handed over.
pub fn extend(
    projection: &mut Projection,
    home: &HomeSpec,
    data: &Path,
    approvals: &Approvals,
    canonical_home: &Path,
) -> Result<(), ProjectionError> {
    if home.client != Client::Codex {
        return Ok(());
    }
    let id = TargetId::file(canonical_home.join("hooks.json").to_string_lossy());
    let (scope, approval) = match home.class {
        HomeClass::Created if approvals.created_home_consent => {
            (Scope::CreatedHome, Approval::CreatedHomeConsent)
        }
        HomeClass::Created => {
            return Err(ProjectionError::new(Reason::NotApproved, id.to_string()));
        }
        _ => match approvals
            .handovers
            .iter()
            .find(|handover| handover.target == id)
        {
            Some(handover) => (handover.scope, Approval::Handover),
            None => return Ok(()),
        },
    };
    let reviewed = projection
        .targets
        .iter()
        .position(|target| target.id == id)
        .map(|index| projection.targets.remove(index));
    let reviewed_bytes = match &reviewed {
        Some(Target {
            payload: Payload::File { bytes, .. },
            ..
        }) => Some(bytes.as_slice()),
        Some(_) => {
            return Err(ProjectionError::new(
                Reason::UnexpectedOutput,
                id.to_string(),
            ));
        }
        None => None,
    };
    let bytes = compose(data, reviewed_bytes)?;
    projection.deletions.retain(|deletion| *deletion != id);
    projection.targets.push(Target {
        id: id.clone(),
        client: Client::Codex,
        feature: Feature::Hooks,
        kind: TargetKind::File,
        listed: home.root.join("hooks.json"),
        scope,
        approval,
        hash: sha256_hex(&bytes),
        mode: Some(MODE),
        payload: Payload::File { bytes, mode: MODE },
    });
    projection
        .targets
        .sort_by(|left, right| left.id.cmp(&right.id));
    Ok(())
}

/// One record of `hooks/list` (3.2), with the fields ADE compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRecord {
    pub key: String,
    pub event_name: String,
    pub matcher: Option<String>,
    pub handler_type: String,
    pub command: Option<String>,
    pub is_async: bool,
    pub timeout_sec: Option<u64>,
    pub status_message: Option<String>,
    pub additional_context_limit: Option<u64>,
    pub source_path: String,
    pub source: String,
    pub plugin_id: Option<String>,
    pub is_managed: bool,
    pub enabled: bool,
    pub current_hash: String,
    pub trust_status: String,
}

/// The two records ADE's approval is bound to, for the canonical home, with `current_hash` and
/// `trust_status` left to what Codex lists.
pub fn expected(canonical_home: &Path, data: &Path) -> Vec<HookRecord> {
    let source_path = canonical_home
        .join("hooks.json")
        .to_string_lossy()
        .into_owned();
    EVENTS
        .iter()
        .map(|(event, protocol, label)| HookRecord {
            key: format!("{source_path}:{label}:0:0"),
            event_name: (*protocol).to_owned(),
            matcher: None,
            handler_type: "command".to_owned(),
            command: Some(command(data, event)),
            is_async: false,
            timeout_sec: Some(TIMEOUT_SEC),
            status_message: None,
            additional_context_limit: None,
            source_path: source_path.clone(),
            source: "user".to_owned(),
            plugin_id: None,
            is_managed: false,
            enabled: true,
            current_hash: String::new(),
            trust_status: String::new(),
        })
        .collect()
}

/// The approval Codex saves for ADE's SessionStart hook after `/hooks`.
pub(crate) fn session_start_approved(
    fs: &dyn HomeFs,
    canonical_home: &Path,
    data: &Path,
) -> Option<bool> {
    let hook = expected(canonical_home, data)
        .into_iter()
        .find(|hook| hook.event_name == "sessionStart")?;
    Some(approval_recorded(
        &read_config(fs, canonical_home)?,
        &hook.key,
    ))
}

fn read_config(fs: &dyn HomeFs, canonical_home: &Path) -> Option<toml::Table> {
    let config = Guard::new(fs, canonical_home)
        .admit(&canonical_home.join("config.toml"))
        .ok()?;
    if fs.metadata(&config).ok()?.kind != EntryKind::File {
        return None;
    }
    let bytes = fs.read(&config, FILE_LIMIT).ok()?;
    toml::from_str(std::str::from_utf8(&bytes).ok()?).ok()
}

fn approval_recorded(table: &toml::Table, key: &str) -> bool {
    let state = table
        .get("hooks")
        .and_then(|hooks| hooks.get("state"))
        .and_then(|state| state.get(key));
    state.is_some_and(|entry| {
        entry
            .get("trusted_hash")
            .and_then(toml::Value::as_str)
            .is_some()
            && entry.get("enabled").and_then(toml::Value::as_bool) != Some(false)
    })
}

/// Describe the selected home without asking Codex to discover hooks or changing any files.
pub(crate) fn dialogue_setup(
    fs: &dyn HomeFs,
    home: &Path,
    data: &Path,
    kept: bool,
    launch_shape: bool,
) -> CodexDialogueSetup {
    let hooks_path = home.join("hooks.json");
    let mut setup = CodexDialogueSetup {
        hooks_path: hooks_path.to_string_lossy().into_owned(),
        state: CodexHookSetupState::Unreadable,
        launch_shape,
        hook_json: None,
    };
    let Ok(canonical_home) = fs.canonicalize(home) else {
        return setup;
    };
    let listed = canonical_home.join("hooks.json");
    let Ok(path) = Guard::new(fs, &canonical_home).admit(&listed) else {
        return setup;
    };
    if path != listed {
        return setup;
    }
    let document = match fs.metadata(&path) {
        Ok(meta) if meta.kind == EntryKind::File => {
            let Some(document) = fs
                .read(&path, FILE_LIMIT)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            else {
                return setup;
            };
            if !document["hooks"].is_object() {
                return setup;
            }
            document
        }
        Err(error) if error.kind() == ErrorKind::NotFound => json!({"hooks": {}}),
        _ => return setup,
    };
    let canonical_data = fs.canonicalize(data).unwrap_or_else(|_| data.to_owned());
    let definitions = ade_document(&canonical_data);
    let mut missing = Map::new();
    let mut approved = true;
    let config = read_config(fs, &canonical_home);
    for (event, _, label) in EVENTS {
        let group = &definitions["hooks"][event][0];
        if let Some(index) = document["hooks"][event]
            .as_array()
            .and_then(|groups| groups.iter().position(|entry| entry == group))
        {
            let key = format!("{}:{label}:{index}:0", path.display());
            approved &= config
                .as_ref()
                .is_some_and(|table| approval_recorded(table, &key));
        } else {
            missing.insert(event.into(), definitions["hooks"][event].clone());
        }
    }
    setup.state = if !missing.is_empty() {
        if kept {
            setup.hook_json = serde_json::to_string_pretty(&json!({"hooks": missing})).ok();
        }
        CodexHookSetupState::Missing
    } else if approved {
        CodexHookSetupState::ApprovalRecorded
    } else {
        CodexHookSetupState::ApprovalNeeded
    };
    setup
}

/// Whether a listed record is the expected one in every field Codex lists, its hash and trust
/// status aside, and its trust status one ADE may act on.
pub fn matches(listed: &HookRecord, expected: &HookRecord) -> bool {
    let comparable = HookRecord {
        current_hash: String::new(),
        trust_status: String::new(),
        ..listed.clone()
    };
    comparable == *expected
        && !listed.current_hash.is_empty()
        && matches!(
            listed.trust_status.as_str(),
            "untrusted" | "modified" | "trusted"
        )
}

/// The plugin file read of 3.2: `config.toml`, read with a bounded parser that keeps only the
/// `plugins` table's keys and `enabled` values, must have no plugin whose `enabled` is not
/// `false`, and the home's `plugins/` folder must be absent or empty. Anything unreadable counts
/// as an enabled plugin, so ADE starts nothing.
pub fn enabled_plugin(fs: &dyn HomeFs, home: &Path) -> bool {
    let config = home.join("config.toml");
    match fs.metadata(&config) {
        Ok(meta) if meta.kind == EntryKind::File => {
            let Ok(resolved) = Guard::new(fs, home).admit(&config) else {
                return true;
            };
            let Ok(bytes) = fs.read(&resolved, FILE_LIMIT) else {
                return true;
            };
            if plugins_enabled(&bytes) != Some(false) {
                return true;
            }
        }
        Ok(_) => return true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return true,
    }
    match fs.metadata(&home.join("plugins")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Ok(meta) if meta.kind == EntryKind::Dir => fs
            .read_dir(&home.join("plugins"))
            .map_or(true, |entries| !entries.is_empty()),
        _ => true,
    }
}

/// `Some(true)` when a plugin is on, `None` when the file cannot be read as TOML.
fn plugins_enabled(bytes: &[u8]) -> Option<bool> {
    let table: toml::Table = toml::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
    let Some(plugins) = table.get("plugins") else {
        return Some(false);
    };
    let plugins = plugins.as_table()?;
    Some(plugins.values().any(|plugin| {
        plugin
            .as_table()
            .and_then(|plugin| plugin.get("enabled"))
            .and_then(toml::Value::as_bool)
            != Some(false)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_the_forwarder_and_repairs_a_dangling_link_on_symlink_platforms() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().join("data");
        let core = folder.path().join("current-core");
        std::fs::write(&core, b"current core").unwrap();
        let path = forwarder(&data);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // The Windows launcher is a copy, so only Unix-like hosts can have a dangling link.
        if ade_platform::host_os() != ade_platform::HostOs::Windows {
            let old = folder.path().join("removed-core");
            std::fs::write(&old, b"old core").unwrap();
            ade_platform::link_executable(&old, &path).unwrap();
            std::fs::remove_file(old).unwrap();
            assert!(path.is_symlink());
            assert!(!path.exists());
        }

        ensure_forwarder(&data, &core).unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"current core");
    }

    #[test]
    fn ades_entries_come_first_and_reviewed_hooks_follow() {
        let data = Path::new("/data/ade");
        let reviewed = br#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "echo hi"}]}],
            "Stop": [{"hooks": [{"type": "command", "command": "echo stop"}]}]}}"#;
        let bytes = compose(data, Some(reviewed)).unwrap();
        let document: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(document["description"], DESCRIPTION);
        let start = document["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(
            start[0]["hooks"][0]["command"],
            "exec '/data/ade/bin/ade-hook' --ade-hook codex_hook SessionStart"
        );
        assert_eq!(start[0]["hooks"][0]["timeout"], 5);
        assert_eq!(start[1]["hooks"][0]["command"], "echo hi");
        assert!(start[0].get("matcher").is_none());
        assert_eq!(
            document["hooks"]["PermissionRequest"][0]["hooks"][0]["command"],
            "exec '/data/ade/bin/ade-hook' --ade-hook codex_hook PermissionRequest"
        );
        assert_eq!(
            document["hooks"]["Stop"][0]["hooks"][0]["command"],
            "echo stop"
        );
        // The same inputs give the same bytes, so the trusted hash stays.
        assert_eq!(bytes, compose(data, Some(reviewed)).unwrap());
    }

    #[test]
    fn a_plugin_counts_unless_it_is_switched_off() {
        assert_eq!(plugins_enabled(b"model = \"x\"\n"), Some(false));
        assert_eq!(
            plugins_enabled(b"[plugins.\"a@b\"]\nenabled = false\n"),
            Some(false)
        );
        assert_eq!(
            plugins_enabled(b"[plugins.\"a@b\"]\nenabled = true\n"),
            Some(true)
        );
        assert_eq!(plugins_enabled(b"[plugins.\"a@b\"]\n"), Some(true));
        assert_eq!(plugins_enabled(b"not = [toml"), None);
    }
}
