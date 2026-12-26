//! The list of models that Claude Code gives for a subscription: the question, the copy that is
//! kept per account, the names that stand until one is read, and the model of the default row
//! (core-ipc.md 14.3).

use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use ade_platform::{FileId, Paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{accounts::models::model_id, store::AccountRecord, wire::accounts::AccountModelOption};

/// The second line of the question about the limits (accounts.md 1.5, rule 10).
pub(in crate::accounts) const REQUEST: &[u8] = concat!(
    r#"{"type":"control_request","request_id":"ade-models","request":{"subtype":"list_models"}}"#,
    "\n"
)
.as_bytes();
const REQUEST_ID: &str = "ade-models";
/// A list this old is asked for again.
pub(in crate::accounts) const FRESH_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_MODELS: usize = 512;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// What Claude Code's documentation names, each for the newest model of its family.
const DOCUMENTED: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
/// The newest of them. A version of the client that is refused may not know it.
pub(super) const NEWEST: &str = "fable";

/// What one answer says: the entries in the program's own order, and the model behind its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::accounts) struct List {
    pub(super) models: Vec<AccountModelOption>,
    pub(super) default: Option<String>,
}

/// A list as it is kept: whose folder it was read in, and when.
#[derive(Clone, Deserialize, Serialize)]
pub(in crate::accounts) struct Kept {
    home: FileId,
    path: PathBuf,
    pub(in crate::accounts) read_at: i64,
    pub(super) models: Vec<AccountModelOption>,
    pub(super) default: Option<String>,
}

fn response(output: &[u8]) -> Option<Value> {
    output
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find(|event| {
            event["type"] == "control_response" && event["response"]["request_id"] == REQUEST_ID
        })
}

/// Whether the output holds the answer to the second line, of whatever kind.
pub(in crate::accounts) fn answered(output: &[u8]) -> bool {
    response(output).is_some()
}

/// The list of an output, when it has one that is whole.
pub(in crate::accounts) fn parse(output: &[u8], efforts: &[&str]) -> Option<List> {
    let event = response(output)?;
    let answer = &event["response"];
    if answer["subtype"] != "success" {
        return None;
    }
    let entries = answer["response"]["models"]
        .as_array()
        .filter(|entries| entries.len() <= MAX_MODELS)?;
    let mut list = List {
        models: Vec::with_capacity(entries.len()),
        default: None,
    };
    for entry in entries {
        let id = entry["value"].as_str().and_then(model_id)?;
        let resolved = entry["resolvedModel"].as_str().and_then(model_id);
        if id == "default" {
            list.default = resolved;
            continue;
        }
        list.models.push(AccountModelOption {
            id,
            resolved_id: resolved,
            display_name: super::label(&entry["displayName"]),
            efforts: levels(entry, efforts),
            output_micros_per_mtok: None,
        });
    }
    (!list.models.is_empty()).then_some(list)
}

/// The levels of `known` that the entry takes. Claude Code's `ultracode` is a setting of its own
/// that runs at `xhigh`, so it goes where that level does. `None`: the general list counts.
fn levels(entry: &Value, known: &[&str]) -> Option<Vec<String>> {
    let Some(named) = entry["supportedEffortLevels"].as_array() else {
        let takes = entry["supportsEffort"].as_bool() == Some(true);
        return (!takes).then(Vec::new);
    };
    let has = |level: &str| named.iter().any(|name| name.as_str() == Some(level));
    Some(
        known
            .iter()
            .filter(|level| has(level) || **level == "ultracode" && has("xhigh"))
            .map(|level| (*level).into())
            .collect(),
    )
}

/// The documented names, for a folder that has given no list.
pub(in crate::accounts) fn documented() -> Vec<AccountModelOption> {
    DOCUMENTED
        .into_iter()
        .map(|id| AccountModelOption {
            id: id.into(),
            resolved_id: None,
            display_name: None,
            efforts: None,
            output_micros_per_mtok: None,
        })
        .collect()
}

/// The lists that are kept, one file for an account in adehq's cache folder.
#[derive(Default)]
pub(in crate::accounts) struct Lists {
    read: Mutex<HashMap<String, Option<Kept>>>,
    /// The accounts whose client was to be asked and brought no list. In memory only.
    missed: Mutex<HashMap<String, Miss>>,
}

struct Miss {
    home: FileId,
    version: String,
    at: i64,
}

fn file(paths: &dyn Paths, id: &str) -> PathBuf {
    paths
        .dirs()
        .cache
        .join("model-lists")
        .join(format!("{id}.json"))
}

fn stored(path: &Path) -> Option<Kept> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_FILE_BYTES)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten()
}

impl Lists {
    /// The list of the account, if it was read in the folder that the account has now.
    pub(in crate::accounts) fn kept(&self, paths: &dyn Paths, row: &AccountRecord) -> Option<Kept> {
        let id = &row.account.id;
        let mut read = self.read.lock().expect("model lists poisoned");
        read.entry(id.clone())
            .or_insert_with(|| stored(&file(paths, id)))
            .clone()
            .filter(|kept| kept.home == row.file_id && kept.path == row.canonical.as_path())
    }

    pub(super) fn in_memory_names(&self, row: &AccountRecord) -> Vec<AccountModelOption> {
        // The store can be locked here, so a concurrent list file read cannot hold the view.
        let Ok(read) = self.read.try_lock() else {
            return Vec::new();
        };
        read.get(&row.account.id)
            .and_then(Option::as_ref)
            .filter(|kept| kept.home == row.file_id && kept.path == row.canonical.as_path())
            .map(|kept| kept.models.clone())
            .unwrap_or_default()
    }

    /// Replaces the list of the account. A copy that cannot be written still serves this run.
    pub(in crate::accounts) fn keep(
        &self,
        paths: &dyn Paths,
        row: &AccountRecord,
        list: List,
        at: i64,
    ) {
        let kept = Kept {
            home: row.file_id.clone(),
            path: row.canonical.as_path().to_owned(),
            read_at: at,
            models: list.models,
            default: list.default,
        };
        let path = file(paths, &row.account.id);
        let mut read = self.read.lock().expect("model lists poisoned");
        if let (Some(folder), Ok(bytes)) = (path.parent(), serde_json::to_vec(&kept))
            && fs::create_dir_all(folder).is_ok()
        {
            let _ = ade_memory::bundled::write_atomic(&path, &bytes);
        }
        read.insert(row.account.id.clone(), Some(kept));
        self.misses().remove(&row.account.id);
    }

    /// Notes that the client of this version brought no list in the account's folder.
    pub(in crate::accounts) fn miss(&self, row: &AccountRecord, version: &str, at: i64) {
        let miss = Miss {
            home: row.file_id.clone(),
            version: version.into(),
            at,
        };
        self.misses().insert(row.account.id.clone(), miss);
    }

    /// Whether that is as fresh as a list would be.
    pub(in crate::accounts) fn missed(&self, row: &AccountRecord, version: &str, at: i64) -> bool {
        self.misses().get(&row.account.id).is_some_and(|miss| {
            miss.home == row.file_id && miss.version == version && at - miss.at < FRESH_MS
        })
    }

    fn misses(&self) -> MutexGuard<'_, HashMap<String, Miss>> {
        self.missed.lock().expect("model lists poisoned")
    }

    /// Signed out, another person, another folder or a removed account.
    pub(in crate::accounts) fn remove(&self, paths: &dyn Paths, id: &str) {
        let mut read = self.read.lock().expect("model lists poisoned");
        let _ = fs::remove_file(file(paths, id));
        read.insert(id.into(), None);
        self.misses().remove(id);
    }
}

/// The model that a role starts with when none is named for it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Named {
    Model(String),
    /// Nothing names one, so it is the list's own default.
    ListDefault,
    /// adehq cannot tell, so it names nothing.
    Unknown,
}

/// As Claude Code picks it: `env.ANTHROPIC_MODEL` of the settings, then `ANTHROPIC_MODEL` of the
/// environment the role starts in, then `model` of the settings. Each of the two settings comes
/// from the first of the project's local file, the project's file and the account's file that has
/// it. Only those two fields are read.
pub(super) fn named(home: &Path, project: Option<&Path>, launch: Option<&str>) -> Named {
    let mut files = Vec::with_capacity(3);
    if let Some(project) = project {
        let folder = project.join(".claude");
        files.push(folder.join("settings.local.json"));
        files.push(folder.join("settings.json"));
    }
    files.push(home.join("settings.json"));
    let (mut variable, mut model) = (None, None);
    for path in files {
        let Ok(settings) = settings(&path) else {
            return Named::Unknown;
        };
        variable = variable.or_else(|| settings.get("env")?.get("ANTHROPIC_MODEL").cloned());
        model = model.or_else(|| settings.get("model").cloned());
    }
    let text = |value: Value| match value {
        Value::String(value) => Some(value),
        _ => None,
    };
    let chosen = match (variable, launch.filter(|value| !value.is_empty()), model) {
        (Some(value), ..) => text(value),
        (None, Some(value), _) => Some(value.to_owned()),
        (None, None, Some(value)) => text(value),
        (None, None, None) => return Named::ListDefault,
    };
    match chosen.as_deref() {
        Some("" | "default") => Named::ListDefault,
        // Two models, by the mode of the session.
        Some("opusplan" | "opusplan[1m]") => Named::Unknown,
        Some(value) => model_id(value).map_or(Named::Unknown, Named::Model),
        None => Named::Unknown,
    }
}

/// The settings of a file that may be missing. `Err`: it is there and cannot be read as settings.
fn settings(path: &Path) -> Result<serde_json::Map<String, Value>, ()> {
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    match fs::metadata(path) {
        Ok(found) if found.is_file() && found.len() <= MAX_BYTES => {
            let bytes = fs::read(path).map_err(drop)?;
            serde_json::from_slice(&bytes).map_err(drop)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(serde_json::Map::new()),
        _ => Err(()),
    }
}

#[cfg(test)]
#[path = "claude_list_tests.rs"]
mod tests;
