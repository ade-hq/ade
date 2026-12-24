//! The production side of a projector: the scratch generation of a revision through the engine
//! (1.7), with the Codex targets ADE composes itself (3.2, 2.5), and «Взять изменения в источник»
//! for skill directories (1.9).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde_json::json;

use super::{
    Approval, Client, Feature, ProjectionError, Reason, Scope, TargetId, TargetKind, approved,
    catalogue,
    catalogue::{CatalogueRecord, Fixed},
    codex_hooks,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::{FILE_LIMIT, FileDigest, dir_hash, sha256_hex, value_hash},
    journal::Content,
    manifest::{Manifest, ManifestStore},
    project::{Approvals, Engine, OwnerRoot, Payload, ProjectRequest, Projection, Target},
    projector::{CHANGED_AFTER_REVIEW, Generate, Import, Inputs, PausedTarget},
    rows::{HomeClass, HomeSpec},
    source::{Change, ReviseError, SourceRepo},
};

pub struct EngineGenerator<'a> {
    pub engine: &'a Engine<'a>,
    pub account_id: &'a str,
    pub client: Client,
    pub features: &'a [Feature],
    pub owner_trees: &'a [OwnerRoot],
    pub home: &'a HomeSpec,
    pub approvals: &'a Approvals,
    /// ADE's data folder, canonical: the forwarder and `ade-mcp` live in its `bin/`.
    pub data: &'a Path,
    /// The home, canonical.
    pub canonical_home: &'a Path,
    pub catalogue: &'a dyn CatalogueRecord,
    /// A project on the account has its memory on (S11-d): the created Codex home gets ADE's
    /// `mcp_servers.ade-memory` key (2.2, section 4).
    pub memory: bool,
}

/// Use the latest approved roots and targets even when restarting waiting work or applying again.
pub(super) struct AdoptionGenerator<'a> {
    pub generator: EngineGenerator<'a>,
    pub manifests: &'a ManifestStore,
    /// A person approved their own skills and rules for the homes ADE creates (1.6). The revision
    /// names the copy, and the run writes rules and skills only.
    pub own: Option<&'a approved::Store>,
}

impl Generate for AdoptionGenerator<'_> {
    fn generate(
        &self,
        revision: &str,
        n: u64,
        active: Option<&Manifest>,
        inputs: Option<&Inputs>,
    ) -> Result<(Projection, Inputs), ProjectionError> {
        let Some((baseline, adoption)) = self.manifests.read_adoption(self.generator.account_id)?
        else {
            let Some(own) = self.own else {
                return self.generator.generate(revision, n, active, inputs);
            };
            let trees = own.roots(revision)?;
            let generator = EngineGenerator {
                features: &approved::FEATURES,
                owner_trees: &trees,
                memory: false,
                ..self.generator
            };
            return generator.run(revision, n, active, inputs, false);
        };
        let generator = EngineGenerator {
            features: &adoption.features(),
            owner_trees: &adoption.owner_roots,
            approvals: &adoption.approvals(&baseline),
            ..self.generator
        };
        let first_write = active.is_some_and(|active| active.n == baseline.n);
        let generated = generator
            .generate(revision, n, active, inputs)
            .map_err(|mut error| {
                if first_write && error.item.as_deref() == Some(TREE_CHANGED) {
                    error.reason = Reason::SourceChanged;
                }
                error
            })?;
        if first_write {
            adoption.verify_projection(&baseline, &generated.0)?;
        }
        Ok(generated)
    }
}

/// `<data>/bin/ade-memory`: the memory launcher.
pub fn ade_memory(data: &Path) -> PathBuf {
    data.join("bin").join(ade_memory::entry::SERVER_NAME)
}

/// The Codex key of ADE's memory server: the launcher, passed the variables of every mode by name.
/// A launch without them (another project, or a `codex` outside ADE) gets a server with no tools.
pub fn memory_entry(data: &Path) -> serde_json::Value {
    use ade_memory::launcher::{BUNDLED_DIR_VAR, MODEL_NETWORK_VAR, OWNER_PROJECT_VAR};
    json!({
        "command": ade_memory(data).to_string_lossy(),
        "args": [],
        "env_vars": [OWNER_PROJECT_VAR, BUNDLED_DIR_VAR, MODEL_NETWORK_VAR],
    })
}

impl Generate for EngineGenerator<'_> {
    fn generate(
        &self,
        revision: &str,
        n: u64,
        active: Option<&Manifest>,
        inputs: Option<&Inputs>,
    ) -> Result<(Projection, Inputs), ProjectionError> {
        self.run(revision, n, active, inputs, true)
    }
}

impl EngineGenerator<'_> {
    /// `codex_targets` adds what ADE composes itself for a Codex home: `hooks.json` and the MCP keys
    /// of `config.toml`. A person's own copy leaves them alone, since Codex gets ADE's hooks at every
    /// launch and the file would register the same hook a second time.
    fn run(
        &self,
        revision: &str,
        n: u64,
        active: Option<&Manifest>,
        inputs: Option<&Inputs>,
        codex_targets: bool,
    ) -> Result<(Projection, Inputs), ProjectionError> {
        // A revision is the source commit, plus the hash of each owner's tree it read (1.6). The
        // trees are read again as they are now; a revision that names other trees cannot be
        // generated again.
        let mut parts = revision.split('+');
        let commit = parts.next().unwrap_or(revision);
        let trees: Vec<&str> = parts.collect();
        // ADE's Codex trust keys are not Rulesync output and never a deletion: the projector
        // keeps them listed (3.2).
        let engine_active = active.map(|manifest| {
            let mut manifest = manifest.clone();
            manifest
                .entries
                .retain(|entry| entry.scope != Scope::CodexTrustKeys);
            manifest
        });
        let generated = self.engine.project(&ProjectRequest {
            account_id: self.account_id,
            n,
            client: self.client,
            features: self.features,
            revision: commit,
            owner_trees: self.owner_trees,
            home: self.home,
            approvals: self.approvals,
            active: engine_active.as_ref(),
        })?;
        // A recorded revision is generated again only from the trees it read: one that read no
        // owner's tree never takes the trees there are now (1.10).
        if inputs.is_some() && trees.is_empty() && !generated.snapshot_hashes.is_empty() {
            return Err(ProjectionError::new(Reason::Source, NO_SNAPSHOT));
        }
        if !trees.is_empty() && trees != generated.snapshot_hashes {
            return Err(ProjectionError::new(Reason::Source, TREE_CHANGED));
        }
        let inputs = match inputs {
            Some(inputs) => inputs.clone(),
            None if !codex_targets => Inputs {
                catalogue: Vec::new(),
                memory: false,
            },
            None => Inputs {
                catalogue: self.catalogue.servers(commit)?,
                memory: self.memory,
            },
        };
        let mut projection = generated.projection;
        if codex_targets && self.client == Client::Codex {
            codex_hooks::extend(
                &mut projection,
                self.home,
                self.data,
                self.approvals,
                self.canonical_home,
            )?;
            catalogue::extend(
                &mut projection,
                self.home,
                self.data,
                self.approvals,
                self.canonical_home,
                &Fixed(inputs.catalogue.clone()),
                &generated.protected,
            )?;
            if inputs.memory
                && self.home.class == HomeClass::Created
                && self.approvals.created_home_consent
                && !generated.protected.contains(ade_memory::entry::SERVER_NAME)
            {
                self.add_memory(&mut projection);
            }
        }
        Ok((projection, inputs))
    }

    fn add_memory(&self, projection: &mut Projection) {
        let config = self
            .canonical_home
            .join("config.toml")
            .to_string_lossy()
            .into_owned();
        let id = TargetId::key(config, &["mcp_servers", ade_memory::entry::SERVER_NAME]);
        if projection.targets.iter().any(|target| target.id == id) {
            return;
        }
        let value = memory_entry(self.data);
        projection.deletions.retain(|deletion| *deletion != id);
        projection.targets.push(Target {
            id,
            client: Client::Codex,
            feature: Feature::Mcp,
            kind: TargetKind::Key,
            listed: self.home.root.join("config.toml"),
            scope: Scope::CreatedHome,
            approval: Approval::CreatedHomeConsent,
            hash: value_hash(&value),
            mode: None,
            payload: Payload::Key(value),
        });
        projection
            .targets
            .sort_by(|left, right| left.id.cmp(&right.id));
    }
}

/// The refusal of a recorded revision that read no owner's tree, now that one is configured.
pub const NO_SNAPSHOT: &str = "the revision recorded no owner's tree";

/// The item of `projection_failed` for a revision whose owner's tree is another one now.
const TREE_CHANGED: &str = "the owner's tree changed since this revision";

/// «Взять изменения в источник» can take this paused target: a skill folder of the home. Any
/// other target offers «Вернуть версию adehq» only.
pub fn takes_changes(home: &Path, target: &PausedTarget) -> bool {
    skill_name(home, target).is_some()
}

fn skill_name<'t>(home: &Path, target: &'t PausedTarget) -> Option<&'t str> {
    let path = Path::new(&target.target.path);
    (target.kind == TargetKind::Dir && path.parent() == Some(home.join("skills").as_path()))
        .then(|| path.file_name()?.to_str())
        .flatten()
}

/// «Взять изменения в источник» for skill directories of the home: each paused skill directory's
/// regular files, read through the guard, replace the source's skill of that name in a new
/// revision. Any other target is not offered this choice; the owner restores it instead.
pub struct SkillImporter<'a> {
    pub fs: &'a dyn HomeFs,
    pub source: &'a SourceRepo<'a>,
    /// The home, canonical: the skills live in its `skills/`.
    pub home: &'a Path,
}

impl SkillImporter<'_> {
    fn files(
        &self,
        dir: &Path,
        prefix: &str,
        out: &mut Vec<(String, Vec<u8>, u32)>,
    ) -> Result<(), ProjectionError> {
        let guard = Guard::new(self.fs, self.home);
        let entries = self
            .fs
            .read_dir(dir)
            .map_err(|_| ProjectionError::new(Reason::Io, prefix.to_owned()))?;
        for entry in entries {
            let relative = format!("{prefix}{}", entry.text());
            let path = dir.join(&entry.name);
            match entry.kind {
                EntryKind::File => {
                    let resolved = guard
                        .admit(&path)
                        .map_err(|_| ProjectionError::new(Reason::Guard, relative.clone()))?;
                    let bytes = self
                        .fs
                        .read(&resolved, FILE_LIMIT)
                        .map_err(|_| ProjectionError::new(Reason::Io, relative.clone()))?;
                    let mode = self
                        .fs
                        .metadata(&resolved)
                        .map_err(|_| ProjectionError::new(Reason::Io, relative.clone()))?
                        .mode;
                    out.push((relative, bytes, mode));
                }
                EntryKind::Dir => self.files(&path, &format!("{relative}/"), out)?,
                EntryKind::Link => return Err(ProjectionError::new(Reason::Link, relative)),
                EntryKind::Other => return Err(ProjectionError::new(Reason::Guard, relative)),
            }
        }
        Ok(())
    }

    fn skill_name<'t>(&self, target: &'t PausedTarget) -> Option<&'t str> {
        skill_name(self.home, target)
    }
}

fn source_files(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path: PathBuf = entry.path();
        if path.is_dir() {
            source_files(&path, &format!("{prefix}{name}/"), out);
        } else {
            out.push(format!("{prefix}{name}"));
        }
    }
}

impl Import for SkillImporter<'_> {
    fn import(&self, targets: &[PausedTarget]) -> Result<String, ProjectionError> {
        let mut change = Change {
            put: Vec::new(),
            remove: Vec::new(),
            message: String::from("Take the home's changes"),
        };
        let mut names = BTreeSet::new();
        for target in targets {
            let Some(name) = self.skill_name(target) else {
                return Err(ProjectionError::new(
                    Reason::UnsupportedSource,
                    target.target.to_string(),
                ));
            };
            names.insert(name.to_owned());
            let prefix = format!(".rulesync/skills/{name}/");
            let mut live = Vec::new();
            if target.found != Some(Content::Absent) {
                self.files(Path::new(&target.target.path), &prefix, &mut live)?;
            }
            // Exactly the bytes the owner reviewed go into the source: what was read must hash to
            // the content recorded at the pause (1.9).
            let digests: Vec<FileDigest> = live
                .iter()
                .map(|(path, bytes, mode)| FileDigest {
                    path: path[prefix.len()..].to_owned(),
                    mode: *mode,
                    sha256: sha256_hex(bytes),
                })
                .collect();
            let read = match target.found {
                Some(Content::Absent) => None,
                _ => Some(dir_hash(&digests)),
            };
            if read.as_deref() != target.found.as_ref().and_then(Content::hash) {
                return Err(ProjectionError::new(Reason::Source, CHANGED_AFTER_REVIEW));
            }
            let mut existing = Vec::new();
            source_files(&self.source.dir().join(&prefix), &prefix, &mut existing);
            change.remove.extend(
                existing
                    .into_iter()
                    .filter(|path| live.iter().all(|(listed, _, _)| listed != path)),
            );
            change
                .put
                .extend(live.into_iter().map(|(path, bytes, _)| (path, bytes)));
        }
        change.message = format!(
            "Take the home's changes to {}",
            names.into_iter().collect::<Vec<_>>().join(", ")
        );
        self.source.revise(&change).map_err(|error| match error {
            ReviseError::Failed(error) => error,
            ReviseError::Refused(items) => ProjectionError::new(
                Reason::UnsupportedSource,
                items
                    .first()
                    .map(|item| item.item.clone())
                    .unwrap_or_default(),
            ),
        })
    }
}
