//! The recorded state of the line, the exclusive create of `rulesync.local.jsonc`, and
//! «Отключить слой» (1.5).
//!
//! ADE creates the file only when the owner chose the layer and all five conditions hold; it
//! creates it exclusively and never opens an existing one for writing. The core records `off`,
//! `shown` or `written`, and for a file it created the content hash, which decides later whether
//! ADE may delete it.

use std::{
    ffi::OsStr,
    io::{self, Write},
    path::{Path, PathBuf},
};

use ade_platform::{Paths, Shells};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    LayerItems, LayerPaths, build,
    check::{ItemState, ItemStatus, Remnant},
    config::{self, Blocker, LayerSource, rulesync_version},
};
use crate::homes::{
    ProjectionError, Reason,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::sha256_hex,
};

const FORMAT: u64 = 1;
const STATE_LIMIT: u64 = 64 * 1024;
const LOCAL_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineState {
    /// The owner has not chosen the layer, or turned it off.
    Off,
    /// ADE showed the line and its conditions and wrote nothing.
    Shown,
    /// ADE created `rulesync.local.jsonc`.
    Written,
}

impl LineState {
    pub fn name(self) -> &'static str {
        match self {
            LineState::Off => "off",
            LineState::Shown => "shown",
            LineState::Written => "written",
        }
    }

    fn parse(name: &str) -> Option<LineState> {
        [LineState::Off, LineState::Shown, LineState::Written]
            .into_iter()
            .find(|state| state.name() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerState {
    pub state: LineState,
    /// The file the line belongs in; the one ADE created when `written`.
    pub local_file: Option<PathBuf>,
    /// The content hash of the file ADE created.
    pub local_hash: Option<String>,
    /// The revision and tree hash of the last layer build.
    pub revision: Option<String>,
    pub layer_hash: Option<String>,
}

impl Default for LayerState {
    fn default() -> Self {
        LayerState {
            state: LineState::Off,
            local_file: None,
            local_hash: None,
            revision: None,
            layer_hash: None,
        }
    }
}

impl LayerState {
    fn to_json(&self) -> Value {
        json!({
            "format": FORMAT,
            "state": self.state.name(),
            "local_file": self.local_file.as_ref().and_then(|path| path.to_str()),
            "local_hash": self.local_hash,
            "revision": self.revision,
            "layer_hash": self.layer_hash,
        })
    }

    fn from_json(value: &Value) -> Option<LayerState> {
        if value.get("format")?.as_u64()? != FORMAT {
            return None;
        }
        let text = |name: &str| match value.get(name)? {
            Value::Null => Some(None),
            Value::String(text) => Some(Some(text.clone())),
            _ => None,
        };
        let state = LineState::parse(value.get("state")?.as_str()?)?;
        let local_file = text("local_file")?.map(PathBuf::from);
        let local_hash = text("local_hash")?;
        // A state that says `written` without the file and its hash cannot guard a deletion.
        if state == LineState::Written && (local_file.is_none() || local_hash.is_none()) {
            return None;
        }
        Some(LayerState {
            state,
            local_file,
            local_hash,
            revision: text("revision")?,
            layer_hash: text("layer_hash")?,
        })
    }
}

/// `<data>/rulesync-layer-state.json`, in ADE's own data folder.
pub struct StateStore<'a> {
    pub paths: &'a dyn Paths,
    pub fs: &'a dyn HomeFs,
}

impl StateStore<'_> {
    fn file(&self) -> PathBuf {
        LayerPaths::new(self.paths).state
    }

    /// No file is `off`. A file that cannot be read is an error, never a guess.
    pub fn read(&self) -> Result<LayerState, ProjectionError> {
        let file = self.file();
        match self.fs.metadata(&file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(LayerState::default());
            }
            Err(_) => return Err(ProjectionError::new(Reason::Io, "layer state")),
            Ok(_) => {}
        }
        let bad = || ProjectionError::new(Reason::Io, "layer state");
        let resolved = Guard::new(self.fs, file.parent().unwrap_or(Path::new("/")))
            .admit(&file)
            .map_err(|_| bad())?;
        let bytes = self.fs.read(&resolved, STATE_LIMIT).map_err(|_| bad())?;
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| LayerState::from_json(&value))
            .ok_or_else(bad)
    }

    /// Replaces the state atomically: a private temporary file, flushed, then renamed over it.
    pub fn write(&self, state: &LayerState) -> Result<(), ProjectionError> {
        let bad = |_| ProjectionError::new(Reason::Io, "layer state");
        let file = self.file();
        if let Some(parent) = file.parent() {
            self.paths.ensure_private_dir(parent).map_err(bad)?;
        }
        let temporary = file.with_extension("json.tmp");
        let _ = std::fs::remove_file(&temporary);
        let mut handle = self.paths.create_private_file(&temporary).map_err(bad)?;
        let bytes = serde_json::to_vec_pretty(&state.to_json())
            .map_err(|_| ProjectionError::new(Reason::Io, "layer state"))?;
        handle
            .write_all(&bytes)
            .map_err(|_| ProjectionError::new(Reason::Io, "layer state"))?;
        self.paths.sync_file(&handle).map_err(bad)?;
        drop(handle);
        std::fs::rename(&temporary, &file)
            .map_err(|_| ProjectionError::new(Reason::Io, "layer state"))
    }

    /// Records the layer a build made, keeping the state of the line.
    pub fn record_build(&self, built: &build::Built) -> Result<(), ProjectionError> {
        let mut state = self.read()?;
        state.revision = Some(built.revision.clone());
        state.layer_hash = Some(built.hash.clone());
        self.write(&state)
    }
}

/// Where the line goes and what ADE needs to decide: his Rulesync folder, and `PATH` for the
/// version row.
pub struct LineContext<'a> {
    pub paths: &'a dyn Paths,
    pub fs: &'a dyn HomeFs,
    pub shells: &'a dyn Shells,
    /// The folder of his `rulesync.jsonc`.
    pub dir: &'a Path,
    /// The `PATH` a shell of his would search for `rulesync`.
    pub path: &'a OsStr,
}

/// What the owner approved in the dialog: the file and its exact content, together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approved<'a> {
    pub destination: &'a Path,
    pub content: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome {
    /// ADE created the file, exclusively.
    Written { path: PathBuf, hash: String },
    /// A condition fails: nothing was written, and the line is shown with the reasons and the
    /// base file and working folder it assumes (see [`preview`]).
    Shown(Vec<Blocker>),
    /// The owner has not chosen the layer in the dialog that showed the file's content.
    NotChosen,
    /// His files changed since the dialog, or the dialog showed another folder: what ADE would
    /// write, or where, is not what he saw.
    Changed,
    /// ADE already created a file for another source and it still exists: turn the layer off
    /// there first. The recorded file is never overwritten in the record.
    OtherSourceActive(PathBuf),
}

/// The plan for the dialog: the file's path and exact content, the blockers, and the assumptions.
pub fn preview(context: &LineContext<'_>) -> Result<config::LayerPlan, ProjectionError> {
    let dir = context
        .fs
        .canonicalize(context.dir)
        .map_err(|_| ProjectionError::new(Reason::Io, "the Rulesync folder"))?;
    let source = LayerSource::read(context.fs, &dir)?;
    let version = rulesync_version(context.fs, context.shells, context.path);
    Ok(config::plan(
        &source,
        version,
        &LayerPaths::new(context.paths).layer,
    ))
}

/// Creates `rulesync.local.jsonc` when the owner chose the layer (`approved` is the canonical
/// destination and the exact content the dialog showed) and all five conditions hold; otherwise
/// writes nothing and records that the line was shown. The layer folder must exist first:
/// Rulesync fails a run whose first root is missing.
pub fn apply(
    context: &LineContext<'_>,
    approved: Option<Approved<'_>>,
) -> Result<WriteOutcome, ProjectionError> {
    let plan = preview(context)?;
    let store = StateStore {
        paths: context.paths,
        fs: context.fs,
    };
    let previous = store.read()?;
    // A file ADE created for another source, still there: that source is settled first.
    if previous.state == LineState::Written
        && let Some(recorded) = &previous.local_file
        && *recorded != plan.line.local_file
        && context.fs.metadata(recorded).is_ok()
    {
        return Ok(WriteOutcome::OtherSourceActive(recorded.clone()));
    }
    if !plan.writable() {
        if previous.state == LineState::Off {
            store.write(&LayerState {
                state: LineState::Shown,
                local_file: Some(plan.line.local_file.clone()),
                ..previous
            })?;
        }
        return Ok(WriteOutcome::Shown(plan.blockers));
    }
    let Some(approved) = approved else {
        return Ok(WriteOutcome::NotChosen);
    };
    if approved.destination != plan.line.local_file || approved.content != plan.line.content {
        return Ok(WriteOutcome::Changed);
    }
    let layer = LayerPaths::new(context.paths).layer;
    if !context
        .fs
        .metadata(&layer)
        .is_ok_and(|meta| meta.kind == EntryKind::Dir)
    {
        return Err(ProjectionError::new(Reason::Source, "layer folder"));
    }
    // Recorded first, so a stop between the create and the record cannot leave a file that ADE
    // would not remove; a state without its file only says the file is already gone.
    let path = plan.line.local_file.clone();
    store.write(&LayerState {
        state: LineState::Written,
        local_file: Some(path.clone()),
        local_hash: Some(plan.line.content_hash.clone()),
        ..previous.clone()
    })?;
    match create_exclusive(&path, plan.line.content.as_bytes()) {
        // Whether or not the last flush succeeded, the file is there and the state says so.
        Ok(()) => Ok(WriteOutcome::Written {
            path,
            hash: plan.line.content_hash,
        }),
        Err(Created::Exists) => {
            store.write(&previous)?;
            Ok(WriteOutcome::Shown(vec![Blocker::ExistingLocalFile]))
        }
        Err(Created::Failed) => {
            store.write(&previous)?;
            Err(ProjectionError::new(Reason::Io, LOCAL_NAME))
        }
    }
}

const LOCAL_NAME: &str = config::LOCAL_FILE;

enum Created {
    /// The name was taken: nothing was created.
    Exists,
    /// Nothing was created.
    Failed,
}

/// A temporary file in the same folder gets the whole content and is flushed; then it is linked
/// to the final name, which fails if the name exists, and removed. The final name therefore
/// never holds a partial file, and an existing file, a link included, is never opened. An error
/// after the link keeps the file and is not reported: the content is whole and recorded.
fn create_exclusive(path: &Path, content: &[u8]) -> Result<(), Created> {
    let parent = path.parent().ok_or(Created::Failed)?;
    let temporary = parent.join(format!(".{LOCAL_NAME}.{}.tmp", Uuid::now_v7().simple()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.sync_all()
        });
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err(Created::Failed);
    }
    let linked = std::fs::hard_link(&temporary, path);
    let _ = std::fs::remove_file(&temporary);
    match linked {
        Ok(()) => {
            let _ = std::fs::File::open(parent).and_then(|dir| dir.sync_all());
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(Created::Exists),
        Err(_) => Err(Created::Failed),
    }
}

/// What happened to the file ADE created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalFileOutcome {
    /// Its content hash equalled the recorded one, so ADE deleted it.
    Removed(PathBuf),
    /// It was already gone.
    AlreadyGone(PathBuf),
    /// Its content changed, so it stays: the owner removes the line himself.
    Changed(PathBuf),
    /// The file changed and the name was taken again before ADE could put it back: it was left
    /// at this private name for the owner.
    Moved(PathBuf),
    /// ADE never created one: the line was only shown, or the layer was never chosen.
    NotCreated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisableReport {
    /// What the layer folder held before it was emptied.
    pub emptied: LayerItems,
    pub local_file: LocalFileOutcome,
    /// Generated copies in his homes that ADE knows of from the last check. His Rulesync removes
    /// them only at a run with `delete` on, and with `delete: false` he removes them by hand.
    pub remnants: Vec<Remnant>,
    /// Leftovers of the exchange that could not be removed.
    pub cleanup_failures: Vec<String>,
}

/// «Отключить слой»: first empties the layer folder and keeps it, then deletes the
/// `rulesync.local.jsonc` ADE created, only while its content hash equals the recorded one. The
/// layer folder is never deleted. `known` is the last check's result.
pub fn disable(
    paths: &dyn Paths,
    fs: &dyn HomeFs,
    known: &[ItemStatus],
) -> Result<DisableReport, ProjectionError> {
    let (emptied, cleanup_failures) = build::empty(paths, fs)?;
    let store = StateStore { paths, fs };
    let mut state = store.read()?;
    let local_file = match (
        &state.state,
        state.local_file.clone(),
        state.local_hash.clone(),
    ) {
        (LineState::Written, Some(path), Some(hash)) => remove_if_unchanged(fs, &path, &hash)?,
        _ => LocalFileOutcome::NotCreated,
    };
    // A file the owner must still remove keeps the state `written`: the layer is off but his line
    // remains, and the hash stays for the next time.
    if !matches!(
        local_file,
        LocalFileOutcome::Changed(_) | LocalFileOutcome::Moved(_)
    ) {
        state = LayerState::default();
    }
    store.write(&state)?;
    Ok(DisableReport {
        emptied,
        local_file,
        remnants: known
            .iter()
            .filter(|status| status.state == ItemState::Present)
            .map(|status| Remnant {
                item: status.item.clone(),
                client: status.client,
                path: status.path.clone(),
                folded: status.folded,
            })
            .collect(),
        cleanup_failures,
    })
}

/// Moves the file to a private name in its folder first, so an editor that saves in the meantime
/// writes a new file under the old name and is never deleted. The moved file is hashed: equal, it
/// is deleted; different, it is linked back (which fails if the name is taken again) and the
/// private name goes.
fn remove_if_unchanged(
    fs: &dyn HomeFs,
    path: &Path,
    hash: &str,
) -> Result<LocalFileOutcome, ProjectionError> {
    match fs.metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(LocalFileOutcome::AlreadyGone(path.to_owned()));
        }
        Err(_) => return Err(ProjectionError::new(Reason::Io, LOCAL_NAME)),
        // A link or a folder in its place is not the file ADE created.
        Ok(meta) if meta.kind != EntryKind::File => {
            return Ok(LocalFileOutcome::Changed(path.to_owned()));
        }
        Ok(_) => {}
    }
    let parent = path.parent().unwrap_or(Path::new("/"));
    let private = parent.join(format!(".{LOCAL_NAME}.{}.off", Uuid::now_v7().simple()));
    match std::fs::rename(path, &private) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(LocalFileOutcome::AlreadyGone(path.to_owned()));
        }
        Err(_) => return Err(ProjectionError::new(Reason::Io, LOCAL_NAME)),
    }
    let current = Guard::new(fs, parent)
        .admit(&private)
        .ok()
        .and_then(|resolved| fs.read(&resolved, LOCAL_LIMIT).ok())
        .map(|bytes| sha256_hex(&bytes));
    if current.as_deref() == Some(hash) {
        std::fs::remove_file(&private).map_err(|_| ProjectionError::new(Reason::Io, LOCAL_NAME))?;
        return Ok(LocalFileOutcome::Removed(path.to_owned()));
    }
    match std::fs::hard_link(&private, path) {
        Ok(()) => {
            std::fs::remove_file(&private)
                .map_err(|_| ProjectionError::new(Reason::Io, LOCAL_NAME))?;
            Ok(LocalFileOutcome::Changed(path.to_owned()))
        }
        Err(_) => Ok(LocalFileOutcome::Moved(private)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorded_state_round_trips_and_a_written_state_needs_its_hash() {
        let state = LayerState {
            state: LineState::Written,
            local_file: Some(PathBuf::from("/r/rulesync.local.jsonc")),
            local_hash: Some("abc".into()),
            revision: Some("rev".into()),
            layer_hash: None,
        };
        assert_eq!(LayerState::from_json(&state.to_json()), Some(state.clone()));
        let mut hashless = state.to_json();
        hashless["local_hash"] = Value::Null;
        assert_eq!(LayerState::from_json(&hashless), None);
        let mut unknown = state.to_json();
        unknown["state"] = json!("maybe");
        assert_eq!(LayerState::from_json(&unknown), None);
        assert_eq!(
            LayerState::from_json(&LayerState::default().to_json()),
            Some(LayerState::default())
        );
    }
}
