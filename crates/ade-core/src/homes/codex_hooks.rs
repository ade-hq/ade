//! Codex `hooks.json` in the homes ADE writes (3.2): ADE's two entries first in their event arrays,
//! so their keys keep group index 0, and the reviewed hooks from the source after them, by the
//! same composer. Also the two records ADE's trust is bound to, and the plugin file read that
//! decides whether ADE may start `codex app-server` in the home.

use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{HostOs, host_os};
use serde_json::{Map, Value, json};

use crate::wire::agents::{CodexDialogueSetup, CodexHookSetupState};

use super::{
    Approval, Client, Feature, ProjectionError, Reason, Scope, TargetId, TargetKind,
    activate::{beside, write_file},
    fs::{EntryKind, HomeFs, StdFs},
    guard::Guard,
    hashing::{FILE_LIMIT, sha256_hex},
    project::{Approvals, Payload, Projection, Target},
    rows::{HomeClass, HomeSpec},
    service::HOOK_LAUNCHER,
};

#[path = "codex_hooks/task_start.rs"]
pub(crate) mod task_start;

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
const PROMPT_CONTEXT_EVENT: &str = "UserPromptSubmit";
const PROMPT_CONTEXT_TRUST_LABEL: &str = "user_prompt_submit";
const MODE: u32 = 0o644;
static INSTALL: Mutex<()> = Mutex::new(());

/// `<data>/bin/ade-hook` (`ade-hook.exe` on Windows): the stable path the installer points at the
/// current core binary. The hash covers the command string, so a version-dependent path would
/// untrust the hooks.
pub fn forwarder(data: &Path) -> PathBuf {
    data.join("bin").join(HOOK_LAUNCHER)
}

/// Kept homes can use the same stable launcher without running a projection.
pub(crate) fn ensure_forwarder(data: &Path, core: &Path) -> std::io::Result<()> {
    super::service::ensure_stable_launcher(data, core, HOOK_LAUNCHER)
}

/// The command of one of ADE's entries: `exec`, so the hook host's shell replaces itself with the
/// forwarder and the forwarder's parent is the Codex process that ran the hook (3.3).
pub fn command(data: &Path, event: &str) -> String {
    format!(
        "exec {} --ade-hook codex_hook {event}",
        ade_platform::quote_hook_argument(&forwarder(data).to_string_lossy())
    )
}

/// What Codex runs on Windows in place of `command`, whose `exec` no shell there knows (3.2).
/// `None` elsewhere: another key would change what ADE compares and hashes.
fn command_windows(data: &Path, event: &str) -> Option<String> {
    (host_os() == HostOs::Windows).then(|| {
        ade_platform::windows_shell_hook_command(
            &forwarder(data).to_string_lossy(),
            &["--ade-hook", "codex_hook", event],
        )
    })
}

/// One of ADE's entries.
fn handler(data: &Path, event: &str) -> Value {
    let mut handler = json!({
        "type": "command",
        "command": command(data, event),
        "timeout": TIMEOUT_SEC,
    });
    if let Some(command) = command_windows(data, event) {
        handler["commandWindows"] = command.into();
    }
    handler
}

/// Whether a listed command runs ADE's forwarder. On Windows ADE writes its path with either slash.
pub(crate) fn names_forwarder(command: &str, data: &Path) -> bool {
    let forwarder = forwarder(data);
    let forwarder = forwarder.to_string_lossy();
    if host_os() == HostOs::Windows {
        let slashes = |text: &str| text.replace('\\', "/");
        slashes(command).contains(&slashes(&forwarder))
    } else {
        command.contains(&*forwarder)
    }
}

/// ADE's file alone, with no reviewed hooks.
pub fn ade_document(data: &Path) -> Value {
    let hooks: Map<String, Value> = EVENTS
        .iter()
        .map(|(event, _, _)| {
            (
                (*event).to_owned(),
                json!([{ "hooks": [handler(data, event)] }]),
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

/// Use the DOS spelling for executable file hooks, including data paths from projection.
fn file_data(data: &Path) -> &Path {
    if host_os() == HostOs::Windows
        && let Some(path) = data.to_str()
        && let Ok(dos) = ade_platform::portable::paths::strip_final_path(path)
    {
        return Path::new(dos);
    }
    data
}

fn file_definitions(data: &Path) -> Vec<Value> {
    let written = file_data(data);
    let mut definitions = vec![ade_document(written)];
    if host_os() == HostOs::Windows
        && let Ok(verbatim) = data.canonicalize()
        && verbatim != written
    {
        // Recognize the definition in an existing file without rewriting its approved hash.
        definitions.push(ade_document(&verbatim));
    }
    definitions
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
    let bytes = compose(file_data(data), reviewed_bytes)?;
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
    let data = file_data(data);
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
            command: Some(command_windows(data, event).unwrap_or_else(|| command(data, event))),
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
    let file = KeptHooks::read(fs, canonical_home).ok()?;
    let document = file.document().ok()?;
    let data = fs.canonicalize(data).unwrap_or_else(|_| data.to_owned());
    let definitions = file_definitions(&data);
    let (event, _, label) = EVENTS[0];
    let config = read_config(fs, file.path.parent()?)?;
    Some(
        document["hooks"][event]
            .as_array()
            .and_then(|groups| installed_group(groups, &definitions, event))
            .is_some_and(|index| file_approval_recorded(fs, &file.path, &config, label, index)),
    )
}

fn installed_group(groups: &[Value], definitions: &[Value], event: &str) -> Option<usize> {
    definitions.iter().find_map(|definition| {
        let expected = &definition["hooks"][event][0];
        groups.iter().position(|group| group == expected)
    })
}

/// Codex 0.178 discovers inline hooks in its SessionFlags layer. Codex assigns
/// these declarations their own approval keys, independent of hooks.json.
pub(crate) fn session_flags(data: &Path) -> Vec<String> {
    let definitions = ade_document(data);
    EVENTS
        .iter()
        .flat_map(|(event, _, _)| {
            let groups = toml::Value::try_from(&definitions["hooks"][event])
                .expect("ADE's hook groups are TOML-compatible");
            ["-c".to_owned(), format!("hooks.{event}={groups}")]
        })
        .collect()
}

/// The prompt hook is independent of the two Dialogue binding approvals.
pub(crate) fn prompt_context_flags(data: &Path) -> [String; 2] {
    let event = PROMPT_CONTEXT_EVENT;
    let groups = json!([{ "hooks": [handler(data, event)] }]);
    let groups = toml::Value::try_from(groups).expect("ADE's hook groups are TOML-compatible");
    ["-c".into(), format!("hooks.{event}={groups}")]
}

pub(crate) fn scoped_dialogue_setup(
    fs: &dyn HomeFs,
    home: &Path,
    launch_shape: bool,
) -> CodexDialogueSetup {
    let approved = scoped_approvals_recorded(fs, home, EVENTS.map(|(_, _, label)| label));
    let state = if approved {
        CodexHookSetupState::ApprovalRecorded
    } else {
        CodexHookSetupState::ApprovalNeeded
    };
    CodexDialogueSetup {
        hooks_path: home.join("config.toml").to_string_lossy().into_owned(),
        state,
        launch_shape,
        hook_revision: None,
        launcher: None,
        launcher_selected: false,
    }
}

pub(crate) fn scoped_role_setup(
    fs: &dyn HomeFs,
    home: &Path,
    launch_shape: bool,
    prompt_context: bool,
    file_hooks_approved: impl FnOnce() -> bool,
) -> CodexDialogueSetup {
    let mut setup = scoped_dialogue_setup(fs, home, launch_shape);
    if prompt_context && !scoped_approvals_recorded(fs, home, [PROMPT_CONTEXT_TRUST_LABEL]) {
        setup.state = CodexHookSetupState::ApprovalNeeded;
    } else if setup.state == CodexHookSetupState::ApprovalNeeded && file_hooks_approved() {
        // Trusted file hooks can supply binding reports for this launch.
        setup.state = CodexHookSetupState::ApprovalRecorded;
    }
    setup
}

/// The approval of the launch hook that confirms a session. The other two add approvals and the
/// phone hint, so a session is seen without them.
pub(crate) fn scoped_session_start_approved(fs: &dyn HomeFs, home: &Path) -> bool {
    scoped_approvals_recorded(fs, home, [EVENTS[0].2])
}

/// Codex opens its hook review at the start while any launch hook has no saved hash. A hook that
/// was switched off keeps its hash and is not asked about again.
pub(crate) fn scoped_review_pending(fs: &dyn HomeFs, home: &Path) -> bool {
    !scoped_records(
        fs,
        home,
        EVENTS
            .map(|(_, _, label)| label)
            .into_iter()
            .chain([PROMPT_CONTEXT_TRUST_LABEL]),
        trusted_hash_recorded,
    )
}

fn scoped_approvals_recorded<'a>(
    fs: &dyn HomeFs,
    home: &Path,
    labels: impl IntoIterator<Item = &'a str>,
) -> bool {
    scoped_records(fs, home, labels, approval_recorded)
}

fn scoped_records<'a>(
    fs: &dyn HomeFs,
    home: &Path,
    labels: impl IntoIterator<Item = &'a str>,
    recorded: fn(&toml::Table, &str) -> bool,
) -> bool {
    fs.canonicalize(home)
        .ok()
        .and_then(|home| read_config(fs, &home))
        .is_some_and(|table| {
            labels
                .into_iter()
                .all(|label| recorded(&table, &scoped_key(label)))
        })
}

fn scoped_key(label: &str) -> String {
    // Matches config_toml_source_path and synthetic_layer_path in Codex's hook discovery.
    let source = if host_os() == HostOs::Windows {
        r"C:\<session-flags>\config.toml"
    } else {
        "/<session-flags>/config.toml"
    };
    format!("{source}:{label}:0:0")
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
    enabled_approval(table, key).is_some()
}

fn file_approval_recorded(
    fs: &dyn HomeFs,
    file: &Path,
    table: &toml::Table,
    label: &str,
    index: usize,
) -> bool {
    file_approval(fs, file, table, label, index).is_some()
}

/// The hash of the enabled approval saved for the group at `index` of this `hooks.json`.
fn file_approval<'a>(
    fs: &dyn HomeFs,
    file: &Path,
    table: &'a toml::Table,
    label: &str,
    index: usize,
) -> Option<&'a str> {
    let key = |path: &Path| format!("{}:{label}:{index}:0", path.display());
    let native = key(file);
    if hook_state(table, &native).is_some() {
        return enabled_approval(table, &native);
    }
    // An older spelling can only refer to the same guarded hooks.json. A current entry,
    // including a disabled one, always takes precedence.
    if host_os() != HostOs::Windows {
        return None;
    }
    let verbatim = file.canonicalize().ok()?;
    if fs.canonicalize(&verbatim).ok().as_deref() != Some(file) {
        return None;
    }
    enabled_approval(table, &key(&verbatim))
}

fn trusted_hash_recorded(table: &toml::Table, key: &str) -> bool {
    saved_hash(table, key).is_some()
}

fn enabled_approval<'a>(table: &'a toml::Table, key: &str) -> Option<&'a str> {
    let entry = hook_state(table, key)?;
    if entry.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    saved_hash(table, key)
}

fn saved_hash<'a>(table: &'a toml::Table, key: &str) -> Option<&'a str> {
    hook_state(table, key)
        .and_then(|entry| entry.get("trusted_hash"))
        .and_then(toml::Value::as_str)
}

fn hook_state<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    table.get("hooks")?.get("state")?.get(key)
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
        hook_revision: None,
        launcher: None,
        launcher_selected: false,
    };
    let Ok(file) = KeptHooks::read(fs, home) else {
        return setup;
    };
    let Ok(document) = file.document() else {
        return setup;
    };
    let canonical_data = fs.canonicalize(data).unwrap_or_else(|_| data.to_owned());
    let definitions = file_definitions(&canonical_data);
    let mut missing = false;
    let mut approved = true;
    let config = read_config(fs, file.path.parent().expect("hooks home"));
    for (event, _, label) in EVENTS {
        let groups = document["hooks"][event].as_array();
        if let Some(index) = groups.and_then(|groups| installed_group(groups, &definitions, event))
        {
            approved &= config
                .as_ref()
                .is_some_and(|table| file_approval_recorded(fs, &file.path, table, label, index));
        } else {
            missing = true;
        }
    }
    setup.state = if missing {
        if kept {
            setup.hook_revision = Some(file.revision());
        }
        CodexHookSetupState::Missing
    } else if approved {
        CodexHookSetupState::ApprovalRecorded
    } else {
        CodexHookSetupState::ApprovalNeeded
    };
    setup
}

struct KeptHooks {
    path: PathBuf,
    current: Option<Vec<u8>>,
    mode: u32,
}

impl KeptHooks {
    fn read(fs: &dyn HomeFs, home: &Path) -> io::Result<Self> {
        let home = fs.canonicalize(home)?;
        let path = home.join("hooks.json");
        if Guard::new(fs, &home).admit(&path).ok().as_ref() != Some(&path) {
            return Err(io::Error::from(ErrorKind::InvalidData));
        }
        let (current, mode) = match fs.metadata(&path) {
            Ok(meta) if meta.kind == EntryKind::File => {
                (Some(fs.read(&path, FILE_LIMIT)?), meta.mode)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (None, 0o600),
            _ => return Err(io::Error::from(ErrorKind::InvalidData)),
        };
        Ok(Self {
            path,
            current,
            mode,
        })
    }

    fn document(&self) -> io::Result<Value> {
        let mut document = match &self.current {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => json!({}),
        };
        let object = document.as_object_mut().ok_or(ErrorKind::InvalidData)?;
        let hooks = object.entry("hooks").or_insert_with(|| json!({}));
        if !hooks.is_object()
            || EVENTS
                .iter()
                .any(|(event, _, _)| hooks.get(event).is_some_and(|groups| !groups.is_array()))
        {
            return Err(io::Error::from(ErrorKind::InvalidData));
        }
        Ok(document)
    }

    fn revision(&self) -> String {
        let content = self.current.as_deref().map(sha256_hex).unwrap_or_default();
        sha256_hex(format!("{}\0{}\0{content}", self.path.display(), self.mode).as_bytes())
    }
}

/// Append the two groups only on an explicit click, and reject a stale view of the file.
pub(crate) fn install_kept(
    paths: Arc<dyn ade_platform::Paths>,
    home: &Path,
    core: &Path,
    revision: &str,
) -> io::Result<()> {
    let _install = INSTALL
        .lock()
        .map_err(|_| io::Error::other("Codex hook installation lock"))?;
    let fs = StdFs::new(paths.clone());
    let stale = || io::Error::from(ErrorKind::AlreadyExists);
    let file = KeptHooks::read(&fs, home).map_err(|_| stale())?;
    if file.revision() != revision {
        return Err(stale());
    }
    let mut document = file.document()?;
    let data = fs.canonicalize(&paths.dirs().data)?;
    let definitions = file_definitions(&data);
    let events = document["hooks"].as_object_mut().expect("validated hooks");
    let mut changed = false;
    for (event, _, _) in EVENTS {
        let groups = events.entry(event).or_insert_with(|| json!([]));
        let groups = groups.as_array_mut().expect("validated hook groups");
        if installed_group(groups, &definitions, event).is_none() {
            groups.push(definitions[0]["hooks"][event][0].clone());
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    ensure_forwarder(&data, core)?;
    let mut bytes = serde_json::to_vec_pretty(&document)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(io::Error::from(ErrorKind::InvalidData));
    }
    let temporary = beside(&file.path, "hooks");
    let result = (|| {
        write_file(&temporary, &bytes, file.mode)?;
        if KeptHooks::read(&fs, home).map_err(|_| stale())?.revision() != revision {
            return Err(stale());
        }
        if file.current.is_none() {
            match paths.durable_rename(&temporary, &file.path) {
                Ok(()) => return Ok(()),
                Err(ade_platform::PlatformError::Conflict { .. }) => return Err(stale()),
                Err(ade_platform::PlatformError::Unsupported { .. }) => {
                    // Publish without replacing a concurrent create when durable rename is unavailable.
                    std::fs::hard_link(&temporary, &file.path)?;
                    std::fs::remove_file(&temporary)?;
                }
                Err(error) => return Err(io::Error::other(error)),
            }
        } else {
            std::fs::rename(&temporary, &file.path)?;
        }
        match paths.sync_dir(file.path.parent().expect("hooks home")) {
            Ok(()) | Err(ade_platform::PlatformError::Unsupported { .. }) => Ok(()),
            Err(error) => Err(io::Error::other(error)),
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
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

    #[tokio::test]
    async fn a_written_codex_file_hook_starts_through_the_windows_shells() {
        use std::{process::Command, time::Duration};

        if host_os() != HostOs::Windows {
            ade_platform::fixture_fs::left_out("the case starts the hook through Windows shells");
            return;
        }
        let scratch = std::env::var_os("RUNNER_TEMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let folder = tempfile::tempdir_in(scratch).unwrap();
        let paths = ade_platform::fake::test_paths(folder.path(), "codexhookrun").unwrap();
        let fs = StdFs::new(paths.clone());
        let home = folder.path().join("account");
        let data = &paths.dirs().data;
        for dir in [&home, data] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let revision = KeptHooks::read(&fs, &home).unwrap().revision();
        // The copied libtest executable reports exactly which hook argument reached it.
        install_kept(
            paths.clone(),
            &home,
            &std::env::current_exe().unwrap(),
            &revision,
        )
        .unwrap();
        let hook = KeptHooks::read(&fs, &home).unwrap().document().unwrap();
        let text = hook["hooks"]["SessionStart"][0]["hooks"][0]["commandWindows"]
            .as_str()
            .unwrap();

        async fn run(command: Command) -> std::process::Output {
            let mut command = tokio::process::Command::from(command);
            tokio::time::timeout(Duration::from_secs(20), command.kill_on_drop(true).output())
                .await
                .expect("Windows hook fixture process timed out")
                .expect("Windows hook fixture process could not start")
        }

        let mut direct = Command::new(forwarder(data));
        direct.args(["--ade-hook", "codex_hook", "SessionStart"]);
        let control = run(direct).await;
        let received_arg = "Unrecognized option: 'ade-hook'";
        assert!(String::from_utf8_lossy(&control.stderr).contains(received_arg));

        // Codex 0.177.1 core/src/shell.rs derives -NoProfile -Command, and
        // hooks/src/engine/command_runner.rs appends the native exit status handling.
        let script = format!(
            "{text}\nif ($?) {{ exit 0 }}\nif ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\nexit 1"
        );
        let mut failed = Vec::new();
        for program in ["pwsh.exe", "powershell.exe"] {
            let mut shell = Command::new(program);
            shell.args(["-NoProfile", "-Command", &script]);
            shell.current_dir(folder.path());
            let result = run(shell).await;
            let stderr = String::from_utf8_lossy(&result.stderr);
            if result.status.code() != control.status.code() || !stderr.contains(received_arg) {
                failed.push(format!("{program}: {} {stderr}", result.status));
            }
            eprintln!("{program}: {} {stderr}", result.status);
        }

        // ProcessStartInfo passes the raw /C argument including Codex's outer quotes.
        let cmd = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_owned());
        let cmd_args = format!("/C \"{text}\"");
        let script = format!(
            "$start = [Diagnostics.ProcessStartInfo]::new('{}', '{}'); \
             $start.UseShellExecute = $false; \
             $child = [Diagnostics.Process]::Start($start); \
             $child.WaitForExit(); exit $child.ExitCode",
            cmd.replace('\'', "''"),
            cmd_args.replace('\'', "''")
        );
        let mut shell = Command::new("powershell.exe");
        shell.current_dir(folder.path());
        shell.args(["-NoProfile", "-Command", &script]);
        let result = run(shell).await;
        let stderr = String::from_utf8_lossy(&result.stderr);
        eprintln!("cmd.exe /C: {} {stderr}", result.status);
        if result.status.code() != control.status.code() || !stderr.contains(received_arg) {
            failed.push(format!("cmd.exe /C: {} {stderr}", result.status));
        }
        assert!(failed.is_empty(), "{text}: {}", failed.join("\n"));

        let projected_data = data.canonicalize().unwrap();
        let mut projection = Projection {
            client: Client::Codex,
            revision: "fixture".to_owned(),
            targets: Vec::new(),
            deletions: Vec::new(),
            left_to_writer: Vec::new(),
        };
        let home_spec = HomeSpec {
            client: Client::Codex,
            class: HomeClass::Created,
            root: home.clone(),
            user_home: folder.path().to_owned(),
        };
        let approvals = Approvals {
            created_home_consent: true,
            ..Approvals::default()
        };
        extend(
            &mut projection,
            &home_spec,
            &projected_data,
            &approvals,
            &home,
        )
        .unwrap();
        let Payload::File { bytes, .. } = &projection.targets[0].payload else {
            panic!("Codex projection did not write a hook file");
        };
        let projected: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(projected["hooks"], hook["hooks"]);
        for (record, (event, _, _)) in expected(&home, &projected_data).iter().zip(EVENTS) {
            assert_eq!(
                record.command.as_deref(),
                hook["hooks"][event][0]["hooks"][0]["commandWindows"].as_str()
            );
        }
    }

    fn assert_saved_file_approval(projected: bool, verbatim_key: bool) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let paths = ade_platform::fake::test_paths(&root, "fileapproval").unwrap();
        let fs = StdFs::new(paths.clone());
        let home = root.join("account");
        let data = &paths.dirs().data;
        for dir in [&home, data] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let dos_data = fs.canonicalize(data).unwrap();
        let projected_data = data.canonicalize().unwrap();
        let written_data = if projected {
            &projected_data
        } else {
            &dos_data
        };
        let file = home.join("hooks.json");
        let bytes = compose(written_data, None).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let source = if verbatim_key {
            file.canonicalize().unwrap()
        } else {
            fs.canonicalize(&file).unwrap()
        };
        let mut config = toml_edit::DocumentMut::new();
        for label in ["session_start", "permission_request"] {
            config["hooks"]["state"][&format!("{}:{label}:0:0", source.display())]["trusted_hash"] =
                toml_edit::value("fixture-approval");
        }
        let config_path = home.join("config.toml");
        std::fs::write(&config_path, config.to_string()).unwrap();

        assert_eq!(session_start_approved(&fs, &home, data), Some(true));
        assert_eq!(
            dialogue_setup(&fs, &home, data, false, true).state,
            CodexHookSetupState::ApprovalRecorded
        );
        install_kept(
            paths.clone(),
            &home,
            &root.join("unused-core"),
            &KeptHooks::read(&fs, &home).unwrap().revision(),
        )
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);

        let native = fs.canonicalize(&file).unwrap();
        config["hooks"]["state"][&format!("{}:session_start:0:0", native.display())]["enabled"] =
            toml_edit::value(false);
        std::fs::write(config_path, config.to_string()).unwrap();
        assert_eq!(session_start_approved(&fs, &home, data), Some(false));
    }

    #[test]
    fn a_projected_codex_file_recognizes_a_saved_native_key() {
        assert_saved_file_approval(true, false);
    }

    #[test]
    fn a_kept_codex_file_recognizes_a_saved_native_key() {
        assert_saved_file_approval(false, false);
    }

    #[test]
    fn a_projected_codex_file_recognizes_a_saved_verbatim_key() {
        assert_saved_file_approval(true, true);
    }

    #[test]
    fn an_approval_for_another_codex_file_does_not_approve_this_one() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let paths = ade_platform::fake::test_paths(&root, "otherapproval").unwrap();
        let fs = StdFs::new(paths.clone());
        let data = &paths.dirs().data;
        let home = root.join("account");
        let other = root.join("other-account");
        for dir in [data, &home, &other] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let legacy_data = data.canonicalize().unwrap();
        let bytes = compose(&legacy_data, None).unwrap();
        std::fs::write(home.join("hooks.json"), &bytes).unwrap();
        let other_hooks = other.join("hooks.json");
        std::fs::write(&other_hooks, bytes).unwrap();
        let mut config = toml_edit::DocumentMut::new();
        for path in [
            fs.canonicalize(&other_hooks).unwrap(),
            other_hooks.canonicalize().unwrap(),
        ] {
            config["hooks"]["state"][&format!("{}:session_start:0:0", path.display())]["trusted_hash"] =
                toml_edit::value("other-file-approval");
        }
        std::fs::write(home.join("config.toml"), config.to_string()).unwrap();
        assert_eq!(session_start_approved(&fs, &home, data), Some(false));
        assert_eq!(
            dialogue_setup(&fs, &home, data, false, true).state,
            CodexHookSetupState::ApprovalNeeded
        );
    }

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
        let request = &document["hooks"]["PermissionRequest"][0];
        // Codex on Windows runs `commandWindows`; elsewhere the entry has no such key.
        if host_os() == HostOs::Windows {
            for (group, event) in [(&start[0], "SessionStart"), (request, "PermissionRequest")] {
                assert_eq!(
                    group["hooks"][0]["commandWindows"],
                    format!("/data/ade/bin/ade-hook.exe --ade-hook codex_hook {event}")
                );
                assert_eq!(
                    group["hooks"][0]["command"],
                    format!(r#"exec "/data/ade\bin\ade-hook.exe" --ade-hook codex_hook {event}"#)
                );
            }
        } else {
            assert_eq!(
                start[0]["hooks"][0]["command"],
                "exec '/data/ade/bin/ade-hook' --ade-hook codex_hook SessionStart"
            );
            assert_eq!(
                request["hooks"][0]["command"],
                "exec '/data/ade/bin/ade-hook' --ade-hook codex_hook PermissionRequest"
            );
            assert!(start[0]["hooks"][0].get("commandWindows").is_none());
            assert!(request["hooks"][0].get("commandWindows").is_none());
        }
        assert_eq!(start[0]["hooks"][0]["timeout"], 5);
        assert_eq!(start[1]["hooks"][0]["command"], "echo hi");
        assert!(start[0].get("matcher").is_none());
        assert_eq!(
            document["hooks"]["Stop"][0]["hooks"][0]["command"],
            "echo stop"
        );
        // The same inputs give the same bytes, so the trusted hash stays.
        assert_eq!(bytes, compose(data, Some(reviewed)).unwrap());
    }

    /// Codex hashes these definitions, so another byte or key would ask every owner to approve
    /// ADE's hooks again.
    #[test]
    fn the_linux_and_macos_hook_definitions_keep_their_bytes() {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out("the case checks the Unix shell hook definition");
            return;
        }
        let data = Path::new("/Users/user/Library/Application Support/it's ade");
        let expected = |event: &str| {
            format!(
                r"exec '/Users/user/Library/Application Support/it'\''s ade/bin/ade-hook' --ade-hook codex_hook {event}"
            )
        };
        let groups = |event| {
            json!([{ "hooks": [
                { "type": "command", "command": expected(event), "timeout": 5 }
            ] }])
        };
        assert_eq!(
            ade_document(data),
            json!({
                "description": "adehq session binding. Managed by adehq; edits pause adehq's updates to this home.",
                "hooks": {
                    "SessionStart": groups("SessionStart"),
                    "PermissionRequest": groups("PermissionRequest"),
                },
            })
        );

        let mut flags = session_flags(data);
        flags.extend(prompt_context_flags(data));
        let events = ["SessionStart", "PermissionRequest", "UserPromptSubmit"];
        assert_eq!(flags.len(), 2 * events.len());
        for (pair, event) in flags.chunks(2).zip(events) {
            assert_eq!(pair[0], "-c");
            let table: toml::Table = toml::from_str(&pair[1]).unwrap();
            let mut hooks = Map::new();
            hooks.insert(event.to_owned(), groups(event));
            assert_eq!(
                serde_json::to_value(table).unwrap(),
                json!({ "hooks": hooks })
            );
        }
    }

    /// What Codex lists on Windows is the command it runs there, and the approval, the `-c` flags
    /// and the search for stray entries all follow it.
    #[test]
    fn windows_lists_and_passes_the_command_codex_runs_there() {
        let data = Path::new("/data/ade");
        let windows = host_os() == HostOs::Windows;
        for (record, (event, _, _)) in expected(Path::new("/home"), data).iter().zip(EVENTS) {
            let listed = record.command.as_deref().unwrap();
            assert_eq!(
                Some(listed),
                handler(data, event)[if windows { "commandWindows" } else { "command" }].as_str()
            );
            assert!(names_forwarder(listed, data));
            assert!(!names_forwarder(listed, Path::new("/data/other")));
        }
        let mut flags = session_flags(data);
        flags.extend(prompt_context_flags(data));
        for flag in flags.iter().filter(|flag| *flag != "-c") {
            assert_eq!(flag.contains("commandWindows"), windows, "{flag}");
        }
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
