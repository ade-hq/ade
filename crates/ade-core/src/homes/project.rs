//! Classification and translation of a scratch run into ADE's targets (1.7 steps 3 to 6), and the
//! engine that runs the whole scratch generation. Nothing here writes into a home.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use ade_platform::Platform;
use serde_json::Value;

use super::{
    Approval, Client, Feature, Owner, ProjectionError, Reason, Scope, TargetId, TargetKind,
    fs::{EntryKind, HomeFs},
    guard::refused_name,
    hashing::{
        FILE_LIMIT, FileDigest, dir_hash, parse_document, sha256_hex, tree_digest, value_hash,
    },
    manifest::{Manifest, ManifestEntry},
    plan::Plan,
    rows::{self, Class, HomeClass, HomeSpec, MixedFile, Placement},
    rulesync::{self, GenerateRequest, Runtime},
    secrets,
    snapshot::{self, Snapshot},
    source::{RefusedItem, SourceRepo},
};

/// What is written for one target. Held in memory only; a manifest keeps hashes.
#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    File {
        bytes: Vec<u8>,
        mode: u32,
    },
    Dir(Vec<DirFile>),
    /// The value at the target's key path.
    Key(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DirFile {
    pub path: String,
    pub mode: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub id: TargetId,
    pub client: Client,
    pub feature: Feature,
    pub kind: TargetKind,
    /// The path as the home lists it, before links are resolved.
    pub listed: PathBuf,
    pub scope: Scope,
    pub approval: Approval,
    /// The content hash the manifest records (1.6).
    pub hash: String,
    pub mode: Option<u32>,
    pub payload: Payload,
}

/// One target the owner handed over in an adoption (1.5), with the scope the dialog showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    pub target: TargetId,
    pub scope: Scope,
}

/// The approvals that cover scopes (1.1).
#[derive(Debug, Clone, Default)]
pub struct Approvals {
    /// The owner's one consent for created homes (O-1).
    pub created_home_consent: bool,
    /// The targets handed over, for an adopted home: manifest 0 and later handovers.
    pub handovers: Vec<Handover>,
}

pub struct TranslateRequest<'a> {
    pub client: Client,
    pub features: &'a [Feature],
    pub revision: &'a str,
    /// The scratch home the run wrote.
    pub scratch: &'a Path,
    pub plan: &'a Plan,
    pub home: &'a HomeSpec,
    pub approvals: &'a Approvals,
    /// The account's active manifest, for the deletions of 1.8.
    pub active: Option<&'a Manifest>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    pub client: Client,
    pub revision: String,
    /// The targets to write, approved and sorted by canonical path and key path.
    pub targets: Vec<Target>,
    /// Targets the active manifest lists as ADE's that the new output lacks (1.7 step 4).
    pub deletions: Vec<TargetId>,
    /// Generated targets of an adopted home that were not handed over: left to their writer
    /// (1.7 step 5). Their live value is never touched. With the scope each would have, they are
    /// also the rows of the adoption preview (1.5 step 1).
    pub left_to_writer: Vec<Candidate>,
}

/// A generated target that no approval covers yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: TargetId,
    pub kind: TargetKind,
    pub scope: Scope,
}

impl Projection {
    /// The manifest entries of the targets: hashes only, never content (1.6).
    pub fn entries(&self) -> Vec<ManifestEntry> {
        self.targets
            .iter()
            .map(|target| ManifestEntry {
                path: target.id.path.clone(),
                kind: target.kind,
                key_path: target.id.key_path.clone(),
                hash: target.hash.clone(),
                mode: target.mode,
                scope: target.scope,
                approval: target.approval,
                revision: self.revision.clone(),
                owner: Owner::Ade,
            })
            .collect()
    }
}

struct ScratchFile {
    rel: String,
    path: PathBuf,
    mode: u32,
}

fn walk_scratch(fs: &dyn HomeFs, root: &Path) -> Result<Vec<ScratchFile>, ProjectionError> {
    fn visit(
        fs: &dyn HomeFs,
        dir: &Path,
        prefix: &str,
        out: &mut Vec<ScratchFile>,
    ) -> Result<(), ProjectionError> {
        let entries = fs
            .read_dir(dir)
            .map_err(|_| ProjectionError::new(Reason::Io, prefix.trim_end_matches('/')))?;
        for entry in entries {
            let rel = format!("{prefix}{}", entry.text());
            let path = dir.join(&entry.name);
            // The owner's snapshot (1.6) is an input of the run, not an output.
            if prefix.is_empty() && entry.kind == EntryKind::Dir && entry.text() == snapshot::FOLDER
            {
                continue;
            }
            if refused_name(&entry.text()).is_some() {
                return Err(ProjectionError::new(Reason::Guard, rel));
            }
            match entry.kind {
                EntryKind::Link => return Err(ProjectionError::new(Reason::Link, rel)),
                EntryKind::Other => {
                    return Err(ProjectionError::new(Reason::UnexpectedOutput, rel));
                }
                EntryKind::Dir => visit(fs, &path, &format!("{rel}/"), out)?,
                EntryKind::File => {
                    let mode = fs.metadata(&path).map(|meta| meta.mode).unwrap_or(0);
                    out.push(ScratchFile { rel, path, mode });
                }
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(fs, root, "", &mut files)?;
    Ok(files)
}

fn read(fs: &dyn HomeFs, file: &ScratchFile) -> Result<Vec<u8>, ProjectionError> {
    fs.read(&file.path, FILE_LIMIT)
        .map_err(|_| ProjectionError::new(Reason::Io, file.rel.clone()))
}

/// 1.7 steps 3 to 6: classify every scratch path and plan operation, translate into ADE's
/// targets, select what an adopted home handed over, and require the approval of each scope.
pub fn translate(
    fs: &dyn HomeFs,
    request: &TranslateRequest<'_>,
) -> Result<Projection, ProjectionError> {
    let files = walk_scratch(fs, request.scratch)?;

    // Step 3: classify. A link was refused while walking; an unsupported output comes before an
    // unexpected one, each in path order.
    let classes: Vec<Class> = files
        .iter()
        .map(|file| rows::classify(request.client, &file.rel))
        .collect();
    for (file, class) in files.iter().zip(&classes) {
        if let Class::Unsupported(item) = class {
            return Err(ProjectionError::new(
                Reason::UnsupportedSource,
                format!("{item} ({})", file.rel),
            ));
        }
    }
    for (file, class) in files.iter().zip(&classes) {
        if *class == Class::Unknown {
            return Err(ProjectionError::new(
                Reason::UnexpectedOutput,
                file.rel.clone(),
            ));
        }
    }
    let written: BTreeSet<&str> = files
        .iter()
        .zip(&classes)
        .filter(|(_, class)| **class != Class::Bookkeeping)
        .map(|(file, _)| file.rel.as_str())
        .collect();
    let planned: BTreeSet<&str> = request.plan.files().collect();
    if let Some(stray) = written.symmetric_difference(&planned).next() {
        return Err(ProjectionError::new(Reason::UnexpectedOutput, *stray));
    }

    // Step 4: translate into ADE's targets.
    let mut drafts = Vec::new();
    let mut skills: BTreeMap<String, Vec<DirFile>> = BTreeMap::new();
    for (file, class) in files.iter().zip(&classes) {
        match class {
            Class::File(feature) => {
                require(request, *feature, &file.rel)?;
                let bytes = read(fs, file)?;
                drafts.push(Draft {
                    rel: file.rel.clone(),
                    feature: *feature,
                    kind: TargetKind::File,
                    key_path: None,
                    hash: sha256_hex(&bytes),
                    mode: Some(file.mode),
                    payload: Payload::File {
                        bytes,
                        mode: file.mode,
                    },
                });
            }
            Class::SkillMember { dir } => {
                require(request, Feature::Skills, &file.rel)?;
                let inner = file.rel[dir.len() + 1..].to_owned();
                skills.entry(dir.clone()).or_default().push(DirFile {
                    path: inner,
                    mode: file.mode,
                    bytes: read(fs, file)?,
                });
            }
            Class::Mixed(spec) => mixed(fs, request, file, spec, &mut drafts)?,
            Class::Bookkeeping | Class::Unsupported(_) | Class::Unknown => {}
        }
    }
    for (dir, files) in skills {
        let digests: Vec<FileDigest> = files
            .iter()
            .map(|file| FileDigest {
                path: file.path.clone(),
                mode: file.mode,
                sha256: sha256_hex(&file.bytes),
            })
            .collect();
        drafts.push(Draft {
            rel: dir,
            feature: Feature::Skills,
            kind: TargetKind::Dir,
            key_path: None,
            hash: dir_hash(&digests),
            mode: None,
            payload: Payload::Dir(files),
        });
    }

    // Where each target lands in the home, and its identity.
    let mut generated = Vec::new();
    for draft in drafts {
        generated.push(place(fs, request, draft)?);
    }
    generated.sort_by(|left, right| left.id.cmp(&right.id));

    let deletions = request
        .active
        .map(|manifest| {
            manifest
                .entries
                .iter()
                .filter(|entry| entry.owner == Owner::Ade)
                .map(ManifestEntry::id)
                .filter(|id| generated.iter().all(|target| target.id != *id))
                .collect()
        })
        .unwrap_or_default();

    // Step 5: select. A created home keeps every target; an adopted one only what was handed over.
    let created = request.home.class == HomeClass::Created;
    let mut targets = Vec::new();
    let mut left_to_writer = Vec::new();
    for placed in generated {
        let handed = request
            .approvals
            .handovers
            .iter()
            .find(|handover| handover.target == placed.id);
        if created || handed.is_some() {
            targets.push((placed, handed));
        } else {
            left_to_writer.push(Candidate {
                id: placed.id,
                kind: placed.kind,
                scope: placed.scope,
            });
        }
    }

    // Step 6: approve. Every remaining target needs the approval of its scope.
    let mut approved = Vec::new();
    for (placed, handed) in targets {
        let approval = match (created, placed.scope, handed) {
            (true, Scope::CreatedHome, _) if request.approvals.created_home_consent => {
                Approval::CreatedHomeConsent
            }
            (false, scope, Some(handover)) if handover.scope == scope => Approval::Handover,
            _ => {
                return Err(ProjectionError::new(
                    Reason::NotApproved,
                    placed.id.to_string(),
                ));
            }
        };
        approved.push(Target {
            id: placed.id,
            client: request.client,
            feature: placed.feature,
            kind: placed.kind,
            listed: placed.listed,
            scope: placed.scope,
            approval,
            hash: placed.hash,
            mode: placed.mode,
            payload: placed.payload,
        });
    }

    Ok(Projection {
        client: request.client,
        revision: request.revision.to_owned(),
        targets: approved,
        deletions,
        left_to_writer,
    })
}

fn require(
    request: &TranslateRequest<'_>,
    feature: Feature,
    rel: &str,
) -> Result<(), ProjectionError> {
    if request.features.contains(&feature) {
        Ok(())
    } else {
        Err(ProjectionError::new(Reason::UnexpectedOutput, rel))
    }
}

struct Draft {
    /// The scratch path of the file, or of the skill directory.
    rel: String,
    feature: Feature,
    kind: TargetKind,
    key_path: Option<Vec<String>>,
    hash: String,
    mode: Option<u32>,
    payload: Payload,
}

struct Placed {
    id: TargetId,
    feature: Feature,
    kind: TargetKind,
    listed: PathBuf,
    scope: Scope,
    hash: String,
    mode: Option<u32>,
    payload: Payload,
}

fn mixed(
    fs: &dyn HomeFs,
    request: &TranslateRequest<'_>,
    file: &ScratchFile,
    spec: &MixedFile,
    drafts: &mut Vec<Draft>,
) -> Result<(), ProjectionError> {
    let bytes = read(fs, file)?;
    let document = parse_document(Path::new(&file.rel), &bytes);
    let Some(Value::Object(map)) = document else {
        return Err(ProjectionError::new(
            Reason::UnexpectedOutput,
            file.rel.clone(),
        ));
    };
    for (key, value) in &map {
        if spec.dropped.contains(&key.as_str()) {
            continue;
        }
        if let Some((_, item)) = spec.unsupported.iter().find(|(top, _)| top == key) {
            return Err(ProjectionError::new(
                Reason::UnsupportedSource,
                format!("{item} ({}: {key})", file.rel),
            ));
        }
        let Some(row) = spec.rows.iter().find(|row| row.top == key) else {
            return Err(ProjectionError::new(
                Reason::UnexpectedOutput,
                format!("{}: {key}", file.rel),
            ));
        };
        require(request, row.feature, &file.rel)?;
        let mut push = |key_path: Vec<String>, value: &Value| {
            drafts.push(Draft {
                rel: file.rel.clone(),
                feature: row.feature,
                kind: TargetKind::Key,
                hash: value_hash(value),
                mode: None,
                payload: Payload::Key(value.clone()),
                key_path: Some(key_path),
            });
        };
        if !row.per_entry {
            push(vec![key.clone()], value);
            continue;
        }
        let Value::Object(entries) = value else {
            return Err(ProjectionError::new(
                Reason::UnexpectedOutput,
                format!("{}: {key}", file.rel),
            ));
        };
        for (name, entry) in entries {
            if row.feature == Feature::Mcp {
                match entry {
                    Value::Object(server) => {
                        if secrets::literal_field(server).is_some() {
                            return Err(ProjectionError::new(Reason::LiteralSecret, name.clone()));
                        }
                    }
                    _ => {
                        return Err(ProjectionError::new(
                            Reason::UnexpectedOutput,
                            format!("{}: {key}.{name}", file.rel),
                        ));
                    }
                }
            }
            push(vec![key.clone(), name.clone()], entry);
        }
    }
    Ok(())
}

fn place(
    fs: &dyn HomeFs,
    request: &TranslateRequest<'_>,
    draft: Draft,
) -> Result<Placed, ProjectionError> {
    let placement: Placement = request
        .home
        .place(&draft.rel)
        .ok_or_else(|| ProjectionError::new(Reason::NotApproved, draft.rel.clone()))?;
    let canonical = |path: &Path| {
        fs.canonicalize(path)
            .map_err(|_| ProjectionError::new(Reason::Io, draft.rel.clone()))
    };
    // Every component below the area must be what the row says, never a link (1.1).
    let below = placement
        .listed
        .strip_prefix(&placement.area)
        .unwrap_or(Path::new(""));
    let expected = canonical(&placement.area)?.join(below);
    let resolved = canonical(&placement.listed)?;
    if resolved != expected {
        return Err(ProjectionError::new(
            Reason::Link,
            placement.listed.to_string_lossy().into_owned(),
        ));
    }
    Ok(Placed {
        id: TargetId {
            path: resolved.to_string_lossy().into_owned(),
            key_path: draft.key_path,
        },
        feature: draft.feature,
        kind: draft.kind,
        listed: placement.listed,
        scope: placement.scope,
        hash: draft.hash,
        mode: draft.mode,
        payload: draft.payload,
    })
}

/// Everything one scratch generation needs from the core.
pub struct Engine<'a> {
    pub platform: &'a Platform,
    pub fs: &'a dyn HomeFs,
    pub runtime: &'a Runtime,
    pub source: &'a SourceRepo<'a>,
    /// ADE's state folder: the scratch directories live in `<state>/projection-scratch/`.
    pub state_dir: &'a Path,
}

pub struct ProjectRequest<'a> {
    pub account_id: &'a str,
    /// The number of the manifest this projection would become.
    pub n: u64,
    pub client: Client,
    pub features: &'a [Feature],
    /// The source commit.
    pub revision: &'a str,
    /// The owner's `.rulesync` folder, when he chose the layer or an adoption for a detected
    /// Rulesync source (1.6). It is read through the guard, copied into scratch and never written.
    pub owner_tree: Option<&'a Path>,
    pub home: &'a HomeSpec,
    pub approvals: &'a Approvals,
    pub active: Option<&'a Manifest>,
}

/// A finished scratch generation: the projection, and the digest of the scratch tree the run
/// wrote, which is byte-identical for the same revision (acceptance).
#[derive(Debug, Clone, PartialEq)]
pub struct Generated {
    pub projection: Projection,
    pub scratch_digest: String,
    /// The owner's tree as copied, when one was read: its hash is part of `projection.revision`.
    pub snapshot_hash: Option<String>,
    /// What the snapshot left out, by name and reason (1.6).
    pub left_out: Vec<RefusedItem>,
}

impl Engine<'_> {
    /// 1.7: a fresh private scratch directory, a checkout of the revision, the pinned Rulesync,
    /// then classification and translation. Both directories are removed afterwards. Reads only:
    /// nothing is written outside `<state>/projection-scratch/`.
    pub fn project(&self, request: &ProjectRequest<'_>) -> Result<Generated, ProjectionError> {
        self.runtime.verify(self.fs)?;
        let paths = &self.platform.paths;
        let account_dir = self
            .state_dir
            .join("projection-scratch")
            .join(request.account_id);
        for dir in [
            self.state_dir.join("projection-scratch"),
            account_dir.clone(),
        ] {
            paths
                .ensure_private_dir(&dir)
                .map_err(|_| ProjectionError::new(Reason::Io, "projection-scratch"))?;
        }
        let scratch = account_dir.join(request.n.to_string());
        let checkout = account_dir.join(format!("{}-source", request.n));
        for fresh in [&scratch, &checkout] {
            if fresh.exists() {
                return Err(ProjectionError::new(
                    Reason::Rulesync,
                    "the scratch directory is not fresh",
                ));
            }
        }
        paths
            .ensure_private_dir(&scratch)
            .map_err(|_| ProjectionError::new(Reason::Io, "projection-scratch"))?;
        let run = self.run(request, &scratch, &checkout);
        let _ = self.source.release(&checkout);
        let _ = std::fs::remove_dir_all(&scratch);
        run
    }

    fn run(
        &self,
        request: &ProjectRequest<'_>,
        scratch: &Path,
        checkout: &Path,
    ) -> Result<Generated, ProjectionError> {
        self.source.checkout(request.revision, checkout)?;
        // Rulesync fails a run whose first input root is missing, and a source with no item yet
        // has no `.rulesync`.
        std::fs::create_dir_all(checkout.join(".rulesync"))
            .map_err(|_| ProjectionError::new(Reason::Io, ".rulesync"))?;
        let snapshot: Option<Snapshot> = request
            .owner_tree
            .map(|tree| snapshot::take(self.fs, tree, &scratch.join(snapshot::FOLDER)))
            .transpose()?;
        let plan = rulesync::generate(
            self.platform,
            self.runtime,
            &GenerateRequest {
                client: request.client,
                features: request.features,
                checkout,
                owner_tree: snapshot.as_ref().map(|snapshot| snapshot.dir.as_path()),
                scratch,
            },
        )?;
        let revision = snapshot::revision(request.revision, snapshot.as_ref());
        let projection = translate(
            self.fs,
            &TranslateRequest {
                client: request.client,
                features: request.features,
                revision: &revision,
                scratch,
                plan: &plan,
                home: request.home,
                approvals: request.approvals,
                active: request.active,
            },
        )?;
        let scratch_digest = tree_digest(scratch)
            .map_err(|_| ProjectionError::new(Reason::Io, "the scratch tree"))?;
        Ok(Generated {
            projection,
            scratch_digest,
            snapshot_hash: snapshot.as_ref().map(|snapshot| snapshot.hash.clone()),
            left_out: snapshot
                .map(|snapshot| snapshot.left_out)
                .unwrap_or_default(),
        })
    }
}
