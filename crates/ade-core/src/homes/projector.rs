//! One account's projection lifecycle (1.8 to 1.10): apply a revision, wait while the client
//! runs, pause on a foreign write, resolve a pause, roll back, and recover a journal. The account's
//! projection state is kept beside its manifests in `<data>/projection/<account id>/state.json`.

use std::{io::Write, path::PathBuf, sync::Arc};

use ade_platform::Paths;
use serde_json::{Value, json};

use super::{
    Owner, ProjectionError, Reason, Roots, Scope, TargetId, TargetKind,
    activate::{Activated, Activator, Foreign, Interrupt, Seam, Step, interrupted},
    drift::{self, DriftKind},
    fs::HomeFs,
    hashing::probe,
    journal::{Content, JournalStore},
    manifest::{Manifest, ManifestStore},
    project::{Projection, account_component},
    running::{ClientHome, ProcessTable, processes_in_home},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateName {
    /// No projection has run for the account yet.
    Never,
    Ok,
    Waiting,
    Paused,
    Failed,
}

impl StateName {
    pub fn name(self) -> &'static str {
        match self {
            StateName::Never => "never",
            StateName::Ok => "ok",
            StateName::Waiting => "waiting",
            StateName::Paused => "paused",
            StateName::Failed => "failed",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [
            StateName::Never,
            StateName::Ok,
            StateName::Waiting,
            StateName::Paused,
            StateName::Failed,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }
}

/// The waiting reason of 1.8.
pub const CLIENT_RUNNING: &str = "client_running";
/// The pause reason of 1.9.
pub const FOREIGN_WRITE: &str = "foreign_write";

/// A paused target as the owner reviews it: its path and the content found, never the content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PausedTarget {
    pub target: TargetId,
    pub kind: TargetKind,
    pub scope: Scope,
    /// The content hash found, `Absent` for a removed target (a link at check time included), or
    /// `None` when it holds an entry the guard refuses: such a target offers neither choice.
    pub found: Option<Content>,
    /// Entries the guard refused, or links, by name: never opened.
    pub refused: Vec<String>,
}

impl PausedTarget {
    fn to_json(&self) -> Value {
        json!({
            "path": self.target.path,
            "key_path": self.target.key_path,
            "kind": self.kind.name(),
            "scope": self.scope.name(),
            "found": match &self.found {
                None => json!({"state": "refused"}),
                Some(Content::Absent) => json!({"state": "removed"}),
                Some(Content::Present { hash, mode }) => json!({"state": "changed", "hash": hash, "mode": mode}),
            },
            "refused": self.refused,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let found = value.get("found")?;
        let found = match found.get("state")?.as_str()? {
            "refused" => None,
            "removed" => Some(Content::Absent),
            "changed" => Some(Content::Present {
                hash: found.get("hash")?.as_str()?.to_owned(),
                mode: match found.get("mode")? {
                    Value::Null => None,
                    number => Some(u32::try_from(number.as_u64()?).ok()?),
                },
            }),
            _ => return None,
        };
        let key_path = match value.get("key_path")? {
            Value::Null => None,
            Value::Array(segments) => Some(
                segments
                    .iter()
                    .map(|segment| segment.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()?,
            ),
            _ => return None,
        };
        Some(PausedTarget {
            target: TargetId {
                path: value.get("path")?.as_str()?.to_owned(),
                key_path,
            },
            kind: match value.get("kind")?.as_str()? {
                "file" => TargetKind::File,
                "dir" => TargetKind::Dir,
                "key" => TargetKind::Key,
                _ => return None,
            },
            scope: Scope::parse(value.get("scope")?.as_str()?)?,
            found,
            refused: value
                .get("refused")?
                .as_array()?
                .iter()
                .map(|name| name.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pause {
    /// Names the pause a resolution answers.
    pub id: String,
    pub targets: Vec<PausedTarget>,
    /// The revision whose activation paused, when there is one: «Вернуть версию adehq» writes it
    /// when no manifest is active yet (a first projection).
    pub revision: Option<String>,
}

/// What a generation read besides the revision, recorded with its manifest so a rollback
/// generates from the same inputs (1.10).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Inputs {
    pub catalogue: Vec<super::catalogue::CatalogueServer>,
    /// ADE's `ade-memory` key was generated (a project's memory is on).
    pub memory: bool,
}

/// What waits for the client to stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    Apply(String),
    Rollback(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionState {
    pub state: StateName,
    /// `client_running`, `foreign_write`, or a `projection_failed` reason.
    pub reason: Option<String>,
    /// The affected paths, never their content.
    pub paths: Vec<String>,
    pub pause: Option<Pause>,
    pub pending: Option<Pending>,
    /// Manifests a rollback named: kept besides the last five (1.6).
    pub pinned: Vec<u64>,
}

impl Default for ProjectionState {
    fn default() -> Self {
        ProjectionState {
            state: StateName::Ok,
            reason: None,
            paths: Vec::new(),
            pause: None,
            pending: None,
            pinned: Vec::new(),
        }
    }
}

impl ProjectionState {
    /// The first write of a handover was refused because the owner's Rulesync is not the one they
    /// reviewed (1.5). Nothing is written, and only a new review goes on.
    pub fn needs_new_review(&self) -> bool {
        self.state == StateName::Failed
            && self.reason.as_deref() == Some(Reason::SourceChanged.name())
    }

    fn to_json(&self) -> Value {
        json!({
            "state": self.state.name(),
            "reason": self.reason,
            "paths": self.paths,
            "pause": self.pause.as_ref().map(|pause| json!({
                "id": pause.id,
                "targets": pause.targets.iter().map(PausedTarget::to_json).collect::<Vec<_>>(),
                "revision": pause.revision,
            })),
            "pending": match &self.pending {
                None => Value::Null,
                Some(Pending::Apply(revision)) => json!({"apply": revision}),
                Some(Pending::Rollback(n)) => json!({"rollback": n}),
            },
            "pinned": self.pinned,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let pause = match value.get("pause")? {
            Value::Null => None,
            pause => Some(Pause {
                revision: pause
                    .get("revision")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                id: pause.get("id")?.as_str()?.to_owned(),
                targets: pause
                    .get("targets")?
                    .as_array()?
                    .iter()
                    .map(PausedTarget::from_json)
                    .collect::<Option<Vec<_>>>()?,
            }),
        };
        let pending = match value.get("pending")? {
            Value::Null => None,
            pending => match (pending.get("apply"), pending.get("rollback")) {
                (Some(revision), None) => Some(Pending::Apply(revision.as_str()?.to_owned())),
                (None, Some(n)) => Some(Pending::Rollback(n.as_u64()?)),
                _ => return None,
            },
        };
        Some(ProjectionState {
            state: StateName::parse(value.get("state")?.as_str()?)?,
            reason: match value.get("reason")? {
                Value::Null => None,
                reason => Some(reason.as_str()?.to_owned()),
            },
            paths: value
                .get("paths")?
                .as_array()?
                .iter()
                .map(|path| path.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?,
            pause,
            pending,
            pinned: value
                .get("pinned")?
                .as_array()?
                .iter()
                .map(Value::as_u64)
                .collect::<Option<Vec<_>>>()?,
        })
    }

    fn paused(foreign: &[PausedTarget], revision: Option<String>) -> Self {
        ProjectionState {
            state: StateName::Paused,
            reason: Some(FOREIGN_WRITE.to_owned()),
            paths: foreign
                .iter()
                .map(|target| target.target.to_string())
                .collect(),
            pause: Some(Pause {
                id: uuid::Uuid::now_v7().to_string(),
                targets: foreign.to_vec(),
                revision,
            }),
            pending: None,
            pinned: Vec::new(),
        }
    }
}

/// `state.json` of each account, beside its manifests.
pub struct StateStore {
    root: PathBuf,
    paths: Arc<dyn Paths>,
}

impl StateStore {
    /// `root` is `<data>/projection`.
    pub fn new(root: PathBuf, paths: Arc<dyn Paths>) -> Self {
        StateStore { root, paths }
    }

    fn file(&self, account_id: &str) -> Result<PathBuf, ProjectionError> {
        Ok(self
            .root
            .join(account_component(account_id)?)
            .join("state.json"))
    }

    pub fn read(&self, account_id: &str) -> Result<ProjectionState, ProjectionError> {
        let path = self.file(account_id)?;
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|value| ProjectionState::from_json(&value))
                .ok_or_else(|| ProjectionError::new(Reason::Io, "state.json")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ProjectionState {
                state: StateName::Never,
                ..ProjectionState::default()
            }),
            Err(_) => Err(ProjectionError::new(Reason::Io, "state.json")),
        }
    }

    fn inputs_file(&self, account_id: &str, n: u64) -> Result<PathBuf, ProjectionError> {
        Ok(self
            .root
            .join(account_component(account_id)?)
            .join(format!("{n}.inputs.json")))
    }

    /// The inputs of manifest `n`, written before the manifest itself.
    pub fn write_inputs(
        &self,
        account_id: &str,
        n: u64,
        inputs: &Inputs,
    ) -> Result<(), ProjectionError> {
        let failed = |_| ProjectionError::new(Reason::Io, format!("{n}.inputs.json"));
        let path = self.inputs_file(account_id, n)?;
        let dir = path.parent().unwrap_or(&self.root).to_path_buf();
        self.paths.ensure_private_dir(&dir).map_err(failed)?;
        let bytes = serde_json::to_vec(inputs)
            .map_err(|_| ProjectionError::new(Reason::Io, format!("{n}.inputs.json")))?;
        let temporary = dir.join(format!("{n}.inputs.json.tmp"));
        let _ = std::fs::remove_file(&temporary);
        let mut file = self.paths.create_private_file(&temporary).map_err(failed)?;
        file.write_all(&bytes)
            .map_err(|_| ProjectionError::new(Reason::Io, format!("{n}.inputs.json")))?;
        self.paths.sync_file(&file).map_err(failed)?;
        drop(file);
        std::fs::rename(&temporary, &path)
            .map_err(|_| ProjectionError::new(Reason::Io, format!("{n}.inputs.json")))?;
        self.paths.sync_dir(&dir).map_err(failed)
    }

    pub fn read_inputs(&self, account_id: &str, n: u64) -> Result<Inputs, ProjectionError> {
        let missing = || ProjectionError::new(Reason::Source, format!("{n}.inputs.json"));
        let bytes = std::fs::read(self.inputs_file(account_id, n)?).map_err(|_| missing())?;
        serde_json::from_slice(&bytes).map_err(|_| missing())
    }

    fn activating_file(&self, account_id: &str) -> Result<PathBuf, ProjectionError> {
        Ok(self.file(account_id)?.with_file_name("activating"))
    }

    /// The revision an activation is writing, kept until the next one: when a stop leaves its
    /// journal before any manifest, the pause recovery makes can restore it (1.9).
    pub fn write_activating(
        &self,
        account_id: &str,
        revision: &str,
    ) -> Result<(), ProjectionError> {
        let file = self.activating_file(account_id)?;
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| ProjectionError::new(Reason::Io, "activating"))?;
        }
        std::fs::write(&file, revision).map_err(|_| ProjectionError::new(Reason::Io, "activating"))
    }

    pub fn read_activating(&self, account_id: &str) -> Option<String> {
        std::fs::read_to_string(self.activating_file(account_id).ok()?).ok()
    }

    pub fn write(&self, account_id: &str, state: &ProjectionState) -> Result<(), ProjectionError> {
        let failed = |_| ProjectionError::new(Reason::Io, "state.json");
        let path = self.file(account_id)?;
        let dir = path
            .parent()
            .expect("the state file has a folder")
            .to_owned();
        self.paths.ensure_private_dir(&self.root).map_err(failed)?;
        self.paths.ensure_private_dir(&dir).map_err(failed)?;
        let temporary = dir.join("state.json.tmp");
        let _ = std::fs::remove_file(&temporary);
        let mut file = self.paths.create_private_file(&temporary).map_err(failed)?;
        file.write_all(&serde_json::to_vec(&state.to_json()).unwrap_or_default())
            .map_err(|_| ProjectionError::new(Reason::Io, "state.json"))?;
        self.paths.sync_file(&file).map_err(failed)?;
        drop(file);
        std::fs::rename(&temporary, &path)
            .map_err(|_| ProjectionError::new(Reason::Io, "state.json"))?;
        self.paths.sync_dir(&dir).map_err(failed)
    }
}

/// The scratch generation of a revision for the account (1.7), against its active manifest. The
/// production one runs the engine with the pinned Rulesync; the fixtures supply projections.
pub trait Generate {
    /// `inputs` are a rollback's recorded ones; `None` reads them as they are now. Returns the
    /// projection and the inputs it read.
    fn generate(
        &self,
        revision: &str,
        n: u64,
        active: Option<&Manifest>,
        inputs: Option<&Inputs>,
    ) -> Result<(Projection, Inputs), ProjectionError>;
}

/// An importer's answer when the bytes it read are not the ones the owner reviewed.
pub const CHANGED_AFTER_REVIEW: &str = "changed after review";

/// «Взять изменения в источник» (1.9): the reviewed targets become a new source revision through
/// the checks of section 5. Returns the revision.
pub trait Import {
    fn import(&self, targets: &[PausedTarget]) -> Result<String, ProjectionError>;
}

/// No import: «Взять изменения в источник» is not offered.
pub struct NoImport;

impl Import for NoImport {
    fn import(&self, targets: &[PausedTarget]) -> Result<String, ProjectionError> {
        Err(ProjectionError::new(
            Reason::UnsupportedSource,
            targets
                .first()
                .map(|target| target.target.to_string())
                .unwrap_or_default(),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// «Взять изменения в источник».
    TakeChanges,
    /// «Вернуть версию adehq».
    Restore,
}

/// The outcome of a resolution request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Applied; the state is the new one.
    Done(ProjectionState),
    /// The paused content changed after review, or a target holds a refused entry: nothing was
    /// written, and the pause was refreshed for a new review.
    Refused(ProjectionState),
}

pub struct Projector<'a> {
    pub account_id: &'a str,
    pub generator_name: &'a str,
    pub fs: &'a dyn HomeFs,
    pub paths: &'a dyn Paths,
    pub roots: &'a Roots,
    pub manifests: &'a ManifestStore,
    pub journal: &'a JournalStore,
    pub states: &'a StateStore,
    pub table: &'a dyn ProcessTable,
    pub home: &'a ClientHome,
    /// Live ADE generations on the account, counted when asked: any one keeps the projection
    /// waiting (1.8).
    pub live_generations: &'a dyn Fn() -> usize,
    /// The account's lock, held by an activation and by ADE's own launches on the account, so no
    /// launch starts between the last client check and the commit.
    pub lock: &'a std::sync::Mutex<()>,
    pub generator: &'a dyn Generate,
    pub importer: &'a dyn Import,
    pub seam: &'a dyn Seam,
}

fn paused_from(foreign: &[Foreign]) -> Vec<PausedTarget> {
    foreign
        .iter()
        .map(|foreign| PausedTarget {
            target: foreign.id.clone(),
            kind: foreign.kind,
            scope: foreign.scope,
            found: foreign.found.clone(),
            refused: if foreign.found.is_none() {
                vec![foreign.id.path.clone()]
            } else {
                Vec::new()
            },
        })
        .collect()
}

fn entry_content(manifest: Option<&Manifest>, id: &TargetId) -> Content {
    manifest
        .and_then(|manifest| manifest.entry(id))
        .map(|entry| Content::Present {
            hash: entry.hash.clone(),
            mode: entry.mode,
        })
        .unwrap_or(Content::Absent)
}

/// The activation steps of a projection (1.8 step 1): each target's pre-image is the active
/// manifest's entry or absence, or for a paused target the content the owner reviewed. A target
/// that already holds its new content needs no step.
pub fn steps(
    projection: &Projection,
    active: Option<&Manifest>,
    reviewed: Option<&Pause>,
) -> Vec<Step> {
    let pre = |id: &TargetId| {
        reviewed
            .and_then(|pause| pause.targets.iter().find(|target| target.target == *id))
            .and_then(|target| target.found.clone())
            .unwrap_or_else(|| entry_content(active, id))
    };
    let mut steps = Vec::new();
    for target in &projection.targets {
        let post = Content::Present {
            hash: target.hash.clone(),
            mode: target.mode,
        };
        let before = pre(&target.id);
        if before == post {
            continue;
        }
        steps.push(Step {
            id: target.id.clone(),
            kind: target.kind,
            scope: target.scope,
            pre: before,
            write: Some(target.payload.clone()),
            post,
        });
    }
    for id in &projection.deletions {
        let Some(entry) = active.and_then(|manifest| manifest.entry(id)) else {
            continue;
        };
        let before = pre(id);
        if before == Content::Absent {
            continue;
        }
        steps.push(Step {
            id: id.clone(),
            kind: entry.kind,
            scope: entry.scope,
            pre: before,
            write: None,
            post: Content::Absent,
        });
    }
    steps
}

impl Projector<'_> {
    fn activator(&self) -> Activator<'_> {
        Activator {
            fs: self.fs,
            paths: self.paths,
            roots: self.roots,
            journal: self.journal,
            seam: self.seam,
        }
    }

    pub fn get(&self) -> Result<ProjectionState, ProjectionError> {
        self.state()
    }

    /// The account's state. The manifest is the commit (1.8): a stop between writing it and
    /// saving the state leaves `never` or an older state, which reads as that projection.
    fn state(&self) -> Result<ProjectionState, ProjectionError> {
        let state = self.states.read(self.account_id)?;
        if state.state == StateName::Never && self.manifests.active(self.account_id)?.is_some() {
            return Ok(ProjectionState {
                pinned: state.pinned,
                ..ProjectionState::default()
            });
        }
        Ok(state)
    }

    /// The account's lock, taken once by each public operation before it reads a journal or
    /// a process, and held to its end (see the lock order in `accounts/projection.rs`).
    fn hold(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The revision a recovery pause restores: the active manifest's, else the one whose first
    /// activation stopped.
    fn recovery_revision(&self, active: Option<&Manifest>) -> Option<String> {
        active
            .map(|active| active.revision.clone())
            .or_else(|| self.states.read_activating(self.account_id))
    }

    /// No live ADE generation on the account, and no process of the client's program in the home.
    pub fn client_stopped(&self) -> bool {
        (self.live_generations)() == 0 && processes_in_home(self.table, self.home).is_empty()
    }

    fn save(&self, state: ProjectionState) -> Result<ProjectionState, ProjectionError> {
        self.states.write(self.account_id, &state)?;
        Ok(state)
    }

    fn pause(
        &self,
        targets: Vec<PausedTarget>,
        pinned: Vec<u64>,
        revision: Option<&str>,
    ) -> Result<ProjectionState, ProjectionError> {
        let mut state = ProjectionState::paused(&targets, revision.map(str::to_owned));
        state.pinned = pinned;
        self.save(state)
    }

    fn fail(&self, error: ProjectionError, pinned: Vec<u64>) -> ProjectionError {
        let _ = self.save(ProjectionState {
            state: StateName::Failed,
            reason: Some(error.reason.name().to_owned()),
            paths: error.item.iter().cloned().collect(),
            pinned,
            ..ProjectionState::default()
        });
        error
    }

    /// The drift check of 1.9 as a pause: every `ade` target of the active manifest, hashed
    /// after the guard.
    fn drift(&self, active: &Manifest) -> Vec<PausedTarget> {
        drift::check(self.fs, self.roots, active)
            .findings
            .into_iter()
            .map(|finding| {
                let blocked = finding.drift == DriftKind::Blocked;
                let entry = active.entry(&finding.target);
                PausedTarget {
                    target: finding.target,
                    kind: finding.kind,
                    scope: entry.map(|entry| entry.scope).unwrap_or(Scope::CreatedHome),
                    found: match finding.drift {
                        DriftKind::Blocked => None,
                        DriftKind::Removed => Some(Content::Absent),
                        DriftKind::Changed => Some(Content::Present {
                            hash: finding.found.unwrap_or_default(),
                            mode: None,
                        }),
                    },
                    refused: if blocked {
                        finding
                            .refused
                            .into_iter()
                            .map(|refusal| refusal.name)
                            .chain(finding.links)
                            .collect()
                    } else {
                        Vec::new()
                    },
                }
            })
            .map(|mut target| {
                // A changed file is recorded with the mode found, so a resolution's pre-image is
                // exactly what the owner reviewed.
                let live_mode = self.live(&target).and_then(|content| match content {
                    Content::Present { mode, .. } => mode,
                    Content::Absent => None,
                });
                if let Some(Content::Present { mode, .. }) = &mut target.found {
                    *mode = live_mode;
                }
                target
            })
            .collect()
    }

    fn live(&self, target: &PausedTarget) -> Option<Content> {
        Content::from_probe(&probe(
            self.fs,
            self.roots.for_scope(target.scope),
            target.kind,
            std::path::Path::new(&target.target.path),
            target.target.key_path.as_deref(),
        ))
    }

    /// Before any activation: a journal left by a stop is recovered, and the live targets must
    /// equal the active manifest. Returns the pause when either finds a foreign write.
    fn prepare(
        &self,
        active: Option<&Manifest>,
    ) -> Result<Option<Vec<PausedTarget>>, ProjectionError> {
        let foreign = self.recover()?;
        if !foreign.is_empty() {
            return Ok(Some(paused_from(&foreign)));
        }
        if let Some(active) = active {
            let drift = self.drift(active);
            if !drift.is_empty() {
                return Ok(Some(drift));
            }
        }
        Ok(None)
    }

    /// A journal left by a stop (1.8). One whose number has a committed manifest belongs to a
    /// finished projection: it is deleted and nothing is reverted. Called only under the account's
    /// lock, by the operations that hold it.
    fn recover(&self) -> Result<Vec<Foreign>, ProjectionError> {
        if let Some(journal) = self.journal.read(self.account_id)?
            && self.manifests.list(self.account_id)?.contains(&journal.n)
        {
            self.journal.delete(self.account_id)?;
            return Ok(Vec::new());
        }
        self.activator().recover(self.account_id)
    }

    fn next_number(&self) -> Result<u64, ProjectionError> {
        Ok(self
            .manifests
            .list(self.account_id)?
            .last()
            .map_or(1, |n| n + 1))
    }

    /// Activates and commits, or pauses; the caller holds the account's lock, which ADE's launches
    /// also take. The client is checked again right before the first write; a client that started during
    /// generation makes the work wait (`pending`), or refuses it when nothing can wait.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        projection: &Projection,
        inputs: &Inputs,
        active: Option<&Manifest>,
        reviewed: Option<&Pause>,
        mut pinned: Vec<u64>,
        pin: Option<u64>,
        revision: &str,
        pending: Option<Pending>,
    ) -> Result<ProjectionState, ProjectionError> {
        if !self.client_stopped() {
            return match pending {
                Some(pending) => self.wait(self.state()?, pending),
                None => Err(ProjectionError::new(Reason::NotApproved, CLIENT_RUNNING)),
            };
        }
        let n = self.next_number()?;
        let steps = steps(projection, active, reviewed);
        self.states.write_activating(self.account_id, revision)?;
        match self.activator().activate(self.account_id, n, &steps)? {
            Activated::Done => {
                let mut manifest =
                    Manifest::from_projection(self.account_id, n, self.generator_name, projection);
                // ADE's Codex trust keys stay listed: a projection never writes them (3.2).
                for entry in active
                    .into_iter()
                    .flat_map(|active| &active.entries)
                    .filter(|entry| entry.scope == Scope::CodexTrustKeys)
                {
                    if manifest.entries.iter().all(|listed| {
                        listed.path != entry.path || listed.key_path != entry.key_path
                    }) {
                        manifest.entries.push(entry.clone());
                    }
                }
                self.states.write_inputs(self.account_id, n, inputs)?;
                self.manifests.write(&manifest)?;
                if self.seam.after_commit() == Interrupt::Crash {
                    return Err(interrupted());
                }
                self.journal.delete(self.account_id)?;
                pinned.extend(pin);
                pinned.sort_unstable();
                pinned.dedup();
                self.manifests.prune(self.account_id, &pinned)?;
                self.save(ProjectionState {
                    pinned,
                    ..ProjectionState::default()
                })
            }
            Activated::Refused(foreign) | Activated::Stopped(foreign) => {
                self.pause(paused_from(&foreign), pinned, Some(revision))
            }
        }
    }

    fn wait(
        &self,
        mut state: ProjectionState,
        pending: Pending,
    ) -> Result<ProjectionState, ProjectionError> {
        state.state = StateName::Waiting;
        state.reason = Some(CLIENT_RUNNING.to_owned());
        state.paths = vec![self.home.home.to_string_lossy().into_owned()];
        state.pending = Some(pending);
        self.save(state)
    }

    /// Projects `revision` into the home (1.7, 1.8). A paused account waits for its resolution; a
    /// running client makes it wait with `client_running`.
    pub fn apply(&self, revision: &str) -> Result<ProjectionState, ProjectionError> {
        let _held = self.hold();
        self.apply_held(revision)
    }

    fn apply_held(&self, revision: &str) -> Result<ProjectionState, ProjectionError> {
        let state = self.state()?;
        if state.state == StateName::Paused {
            return Ok(state);
        }
        let active = self.manifests.active(self.account_id)?;
        let adoption = self.manifests.read_adoption(self.account_id)?;
        let revision = adoption
            .as_ref()
            .filter(|(baseline, _)| active.as_ref().is_some_and(|active| active.n == baseline.n))
            .map_or(revision, |(baseline, _)| baseline.revision.as_str());
        if !self.client_stopped() {
            return self.wait(state, Pending::Apply(revision.to_owned()));
        }
        let pinned = state.pinned.clone();
        if let Some(pause) = self.prepare(active.as_ref())? {
            return self.pause(pause, pinned, Some(revision));
        }
        let n = self.next_number()?;
        let (projection, inputs) = match self.generator.generate(revision, n, active.as_ref(), None)
        {
            Ok(generated) => generated,
            Err(error) => return Err(self.fail(error, pinned)),
        };
        self.run(
            &projection,
            &inputs,
            active.as_ref(),
            None,
            pinned,
            None,
            revision,
            Some(Pending::Apply(revision.to_owned())),
        )
    }

    /// Rolls back to a kept manifest's revision (1.10), generated from the inputs recorded with
    /// it. Only targets the active or the chosen manifest lists as ADE's are touched; manifest 0
    /// (adoption) is never a rollback target.
    pub fn rollback(&self, n: u64) -> Result<ProjectionState, ProjectionError> {
        let _held = self.hold();
        self.rollback_held(n)
    }

    fn rollback_held(&self, n: u64) -> Result<ProjectionState, ProjectionError> {
        let state = self.state()?;
        if state.state == StateName::Paused {
            return Err(ProjectionError::new(
                Reason::NotApproved,
                "the account is paused",
            ));
        }
        let adoption = self.manifests.read_adoption(self.account_id)?;
        if n == 0
            || adoption.is_some_and(|(baseline, _)| n <= baseline.n)
            || !self.manifests.list(self.account_id)?.contains(&n)
        {
            return Err(ProjectionError::new(
                Reason::NotApproved,
                format!("{n}.json"),
            ));
        }
        if !self.client_stopped() {
            return self.wait(state, Pending::Rollback(n));
        }
        let pinned = state.pinned.clone();
        let active = self.manifests.active(self.account_id)?;
        let chosen = self.manifests.read(self.account_id, n)?;
        if let Some(pause) = self.prepare(active.as_ref())? {
            return self.pause(pause, pinned, Some(&chosen.revision));
        }
        let recorded = match self.states.read_inputs(self.account_id, n) {
            Ok(inputs) => inputs,
            Err(error) => return Err(self.fail(error, pinned)),
        };
        let next = self.next_number()?;
        let (mut projection, inputs) =
            match self
                .generator
                .generate(&chosen.revision, next, active.as_ref(), Some(&recorded))
            {
                Ok(generated) => generated,
                Err(error) => return Err(self.fail(error, pinned)),
            };
        let listed = |id: &TargetId| {
            [Some(&chosen), active.as_ref()]
                .into_iter()
                .flatten()
                .any(|manifest| {
                    manifest
                        .entry(id)
                        .is_some_and(|entry| entry.owner == Owner::Ade)
                })
        };
        projection.targets.retain(|target| listed(&target.id));
        projection.deletions.retain(|id| listed(id));
        self.run(
            &projection,
            &inputs,
            active.as_ref(),
            None,
            pinned,
            Some(n),
            &chosen.revision,
            Some(Pending::Rollback(n)),
        )
    }

    /// Runs what waits for the client, once it has stopped (1.8: when the account's generations
    /// end, and at each check of 1.9).
    pub fn retry(&self) -> Result<ProjectionState, ProjectionError> {
        let _held = self.hold();
        self.retry_held()
    }

    fn retry_held(&self) -> Result<ProjectionState, ProjectionError> {
        let state = self.state()?;
        match (&state.state, &state.pending) {
            (StateName::Waiting, Some(Pending::Apply(revision))) => {
                self.apply_held(&revision.clone())
            }
            (StateName::Waiting, Some(Pending::Rollback(n))) => self.rollback_held(*n),
            _ => Ok(state),
        }
    }

    /// The scheduled check of 1.9: a journal left by a stop is recovered (when the client is
    /// stopped), and a foreign write pauses the account. A waiting projection runs once the client
    /// has stopped.
    pub fn check(&self) -> Result<ProjectionState, ProjectionError> {
        let _held = self.hold();
        let state = self.state()?;
        if state.state == StateName::Waiting && self.client_stopped() {
            return self.retry_held();
        }
        self.drift_held()
    }

    /// The check of 1.9 without running waiting work: a journal left by a stop is recovered while
    /// the client is stopped, even on a paused account, and a foreign write pauses the account.
    pub fn drift_check(&self) -> Result<ProjectionState, ProjectionError> {
        let _held = self.hold();
        self.drift_held()
    }

    fn drift_held(&self) -> Result<ProjectionState, ProjectionError> {
        let state = self.state()?;
        let active = self.manifests.active(self.account_id)?;
        if self.client_stopped() {
            let revision = self.recovery_revision(active.as_ref());
            let foreign = self.recover()?;
            if !foreign.is_empty() {
                let mut targets = paused_from(&foreign);
                let earlier = state
                    .pause
                    .as_ref()
                    .filter(|_| state.state == StateName::Paused);
                for target in earlier.iter().flat_map(|pause| &pause.targets) {
                    if targets.iter().all(|known| known.target != target.target) {
                        targets.push(target.clone());
                    }
                }
                let revision = earlier
                    .and_then(|pause| pause.revision.clone())
                    .or(revision);
                return self.pause(targets, state.pinned, revision.as_deref());
            }
        }
        // A new review takes the files as they are then, so what changed in them is no news.
        if state.state == StateName::Paused || state.needs_new_review() {
            return Ok(state);
        }
        let Some(active) = active else {
            return Ok(state);
        };
        let drift = self.drift(&active);
        if drift.is_empty() {
            return Ok(state);
        }
        self.pause(drift, state.pinned, Some(&active.revision))
    }

    /// The paused targets as they are now, and any other drift: what a refreshed pause shows. A
    /// target that holds the active manifest's content again has left the pause.
    fn refreshed(&self, pause: &Pause, active: Option<&Manifest>) -> Vec<PausedTarget> {
        let mut fresh: Vec<PausedTarget> = pause
            .targets
            .iter()
            .map(|target| PausedTarget {
                found: self.live(target),
                refused: if self.live(target).is_none() {
                    target.refused.clone()
                } else {
                    Vec::new()
                },
                ..target.clone()
            })
            .filter(|target| {
                let expected = active
                    .and_then(|active| active.entry(&target.target))
                    .map(|entry| entry.hash.as_str());
                expected.is_none() || target.found.as_ref().and_then(Content::hash) != expected
            })
            .collect();
        for drift in active.map(|active| self.drift(active)).unwrap_or_default() {
            if fresh.iter().all(|known| known.target != drift.target) {
                fresh.push(drift);
            }
        }
        fresh
    }

    fn refresh(
        &self,
        pause: &Pause,
        active: Option<&Manifest>,
        pinned: Vec<u64>,
    ) -> Result<Resolved, ProjectionError> {
        let fresh = self.refreshed(pause, active);
        if fresh.is_empty() {
            return self
                .save(ProjectionState {
                    state: if active.is_some() {
                        StateName::Ok
                    } else {
                        StateName::Never
                    },
                    pinned,
                    ..ProjectionState::default()
                })
                .map(Resolved::Refused);
        }
        self.pause(fresh, pinned, pause.revision.as_deref())
            .map(Resolved::Refused)
    }

    /// Answers the pause `pause_id` (1.9). The paused targets are hashed again first: content that
    /// changed after review, or a refused entry, refuses the resolution and refreshes the pause
    /// from the content as it is now.
    pub fn resolve(&self, pause_id: &str, choice: Choice) -> Result<Resolved, ProjectionError> {
        let _held = self.hold();
        self.resolve_held(pause_id, choice)
    }

    fn resolve_held(&self, pause_id: &str, choice: Choice) -> Result<Resolved, ProjectionError> {
        let state = self.state()?;
        let Some(pause) = state
            .pause
            .clone()
            .filter(|pause| state.state == StateName::Paused && pause.id == pause_id)
        else {
            return Err(ProjectionError::new(Reason::NotApproved, "pause"));
        };
        if !self.client_stopped() {
            return Err(ProjectionError::new(Reason::NotApproved, CLIENT_RUNNING));
        }
        let pinned = state.pinned.clone();
        let reviewed_holds = pause
            .targets
            .iter()
            .all(|target| target.found.is_some() && self.live(target) == target.found);
        let active = self.manifests.active(self.account_id)?;
        if !reviewed_holds {
            return self.refresh(&pause, active.as_ref(), pinned);
        }
        // A journal left by a stop is recovered first; what it finds joins a new review.
        let recovered = self.recovery_revision(active.as_ref());
        let foreign = self.recover()?;
        if !foreign.is_empty() {
            let revision = pause.revision.clone().or(recovered);
            return self
                .pause(paused_from(&foreign), pinned, revision.as_deref())
                .map(Resolved::Refused);
        }
        // «Вернуть версию adehq» writes the active projection again from its recorded inputs.
        let mut recorded = None;
        let revision = match choice {
            Choice::Restore => match (&active, &pause.revision) {
                (Some(active), _) => {
                    let adoption = self.manifests.read_adoption(self.account_id)?;
                    if !adoption.is_some_and(|(baseline, _)| baseline.n == active.n) {
                        recorded = Some(match self.states.read_inputs(self.account_id, active.n) {
                            Ok(inputs) => inputs,
                            Err(error) => return Err(self.fail(error, pinned)),
                        });
                    }
                    active.revision.clone()
                }
                (None, Some(revision)) => revision.clone(),
                (None, None) => {
                    return Err(ProjectionError::new(Reason::NotApproved, "no revision"));
                }
            },
            Choice::TakeChanges => match self.importer.import(&pause.targets) {
                Ok(revision) => revision,
                Err(error) if error.item.as_deref() == Some(CHANGED_AFTER_REVIEW) => {
                    return self.refresh(&pause, active.as_ref(), pinned);
                }
                Err(error) => return Err(error),
            },
        };
        let n = self.next_number()?;
        let (projection, inputs) =
            match self
                .generator
                .generate(&revision, n, active.as_ref(), recorded.as_ref())
            {
                Ok(generated) => generated,
                Err(error) => return Err(self.fail(error, pinned)),
            };
        self.run(
            &projection,
            &inputs,
            active.as_ref(),
            Some(&pause),
            pinned,
            None,
            &revision,
            None,
        )
        .map(Resolved::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_round_trips_with_its_pause_and_pending_work() {
        let state = ProjectionState {
            state: StateName::Paused,
            reason: Some(FOREIGN_WRITE.into()),
            paths: vec!["/h/CLAUDE.md".into()],
            pause: Some(Pause {
                id: "p1".into(),
                revision: Some("r1".into()),
                targets: vec![
                    PausedTarget {
                        target: TargetId::file("/h/CLAUDE.md"),
                        kind: TargetKind::File,
                        scope: Scope::CreatedHome,
                        found: Some(Content::Present {
                            hash: "aa".into(),
                            mode: Some(0o644),
                        }),
                        refused: Vec::new(),
                    },
                    PausedTarget {
                        target: TargetId::file("/h/skills/demo"),
                        kind: TargetKind::Dir,
                        scope: Scope::CreatedHome,
                        found: None,
                        refused: vec![".env".into()],
                    },
                ],
            }),
            pending: Some(Pending::Rollback(3)),
            pinned: vec![3],
        };
        assert_eq!(ProjectionState::from_json(&state.to_json()), Some(state));
    }
}
