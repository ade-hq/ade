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
    guard::{Guard, refused_name},
    hashing::{
        FILE_LIMIT, FileDigest, canonical_json, digest_tree, dir_hash, parse_document, sha256_hex,
        value_at, value_hash,
    },
    hooks::{self, HookApproval},
    manifest::{Manifest, ManifestEntry},
    plan::{Plan, is_plain_relative},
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
    /// The hooks the owner reviewed and enabled, per client (3.4). A hook not listed never
    /// reaches generation.
    pub hooks: Vec<HookApproval>,
}

pub struct TranslateRequest<'a> {
    /// The account the projection is for; the active manifest must be its own.
    pub account_id: &'a str,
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
    pub hash: String,
    pub kind: TargetKind,
    pub scope: Scope,
    /// The row's path in the home is a link to somewhere else: reported under its writer, never
    /// followed and never written (1.1).
    pub link: bool,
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
        guard: &Guard<'_>,
        fs: &dyn HomeFs,
        dir: &Path,
        prefix: &str,
        out: &mut Vec<ScratchFile>,
    ) -> Result<(), ProjectionError> {
        let entries = fs
            .read_dir(dir)
            .map_err(|_| ProjectionError::new(Reason::Io, prefix.trim_end_matches('/')))?;
        // A run writes files, never an empty folder.
        if entries.is_empty() && !prefix.is_empty() {
            return Err(ProjectionError::new(
                Reason::UnexpectedOutput,
                prefix.trim_end_matches('/'),
            ));
        }
        for entry in entries {
            let rel = format!("{prefix}{}", entry.text());
            let path = dir.join(&entry.name);
            // The owner's snapshots (1.6) are inputs of the run, not outputs.
            if prefix.is_empty()
                && entry.kind == EntryKind::Dir
                && snapshot::is_folder(&entry.text())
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
                EntryKind::Dir => {
                    let resolved = guard
                        .admit(&path)
                        .map_err(|_| ProjectionError::new(Reason::Guard, rel.clone()))?;
                    visit(guard, fs, &resolved, &format!("{rel}/"), out)?
                }
                EntryKind::File => {
                    let resolved = guard
                        .admit(&path)
                        .map_err(|_| ProjectionError::new(Reason::Guard, rel.clone()))?;
                    let mode = fs.metadata(&path).map(|meta| meta.mode).unwrap_or(0);
                    out.push(ScratchFile {
                        rel,
                        path: resolved,
                        mode,
                    });
                }
            }
        }
        Ok(())
    }
    let guard = Guard::new(fs, root);
    let mut files = Vec::new();
    visit(&guard, fs, root, "", &mut files)?;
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
    // Every key operation is classified too, whole: it must name a mixed file the run wrote, its
    // first key must be one that a row of the file owns (or is dropped, or known as unsupported),
    // and its full key path must exist in the document the run wrote. Whole-map operations
    // (`mcpServers`, `mcp_servers`) are the one-segment case. The translation below reads the
    // rows, not the plan, so this only has to refuse the unknown.
    for op in request.plan.operations.iter().filter(|op| op.kind == "key") {
        let refuse = || {
            ProjectionError::new(
                Reason::UnexpectedOutput,
                format!("{} (key operation)", op.path),
            )
        };
        let key_path = op.key_path.as_deref().ok_or_else(refuse)?;
        let top = key_path.first().ok_or_else(refuse)?;
        let Class::Mixed(spec) = rows::classify(request.client, &op.path) else {
            return Err(refuse());
        };
        let owned = spec.rows.iter().any(|row| row.top == *top)
            || spec.dropped.contains(&top.as_str())
            || spec.unsupported.iter().any(|(key, _)| key == top);
        let file = files
            .iter()
            .find(|file| file.rel == op.path && written.contains(file.rel.as_str()))
            .ok_or_else(refuse)?;
        let bytes = read(fs, file)?;
        let present = parse_document(Path::new(&file.rel), &bytes)
            .is_some_and(|document| value_at(&document, key_path).is_some());
        if !(owned && present) {
            return Err(refuse());
        }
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

    // Step 5: select. A created home keeps every target; an adopted one only what was handed over.
    // A target behind a link is reported under its writer when it was not handed over, and stops
    // the projection only when it was.
    let created = request.home.class == HomeClass::Created;
    let handover_of = |id: &TargetId| {
        request
            .approvals
            .handovers
            .iter()
            .find(|handover| handover.target == *id)
    };
    let mut targets = Vec::new();
    let mut left_to_writer = Vec::new();
    for placed in generated {
        let handed = handover_of(&placed.id);
        if created || handed.is_some() {
            if placed.link {
                return Err(ProjectionError::new(
                    Reason::Link,
                    placed.listed.to_string_lossy().into_owned(),
                ));
            }
            targets.push((placed, handed));
        } else {
            left_to_writer.push(Candidate {
                id: placed.id,
                hash: placed.hash,
                kind: placed.kind,
                scope: placed.scope,
                link: placed.link,
            });
        }
    }

    // Step 6: approve. Every remaining target, and every deletion, needs the approval of its
    // scope.
    let approval_of =
        |id: &TargetId, scope: Scope, handed: Option<&Handover>| match (created, scope, handed) {
            (true, Scope::CreatedHome, _) if request.approvals.created_home_consent => {
                Ok(Approval::CreatedHomeConsent)
            }
            (false, scope, Some(handover)) if handover.scope == scope => Ok(Approval::Handover),
            _ => Err(ProjectionError::new(Reason::NotApproved, id.to_string())),
        };
    let mut approved = Vec::new();
    for (placed, handed) in targets {
        let approval = approval_of(&placed.id, placed.scope, handed)?;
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

    // Targets the active manifest lists as ADE's that the new output lacks (1.7 step 4): ADE
    // proposes their removal, under the same account, scope and approval as a write.
    let mut deletions = Vec::new();
    if let Some(manifest) = request.active {
        if manifest.account_id != request.account_id {
            return Err(ProjectionError::new(
                Reason::NotApproved,
                "the active manifest of another account",
            ));
        }
        for entry in manifest
            .entries
            .iter()
            .filter(|entry| entry.owner == Owner::Ade)
        {
            let id = entry.id();
            if approved.iter().any(|target| target.id == id) {
                continue;
            }
            approval_of(&id, entry.scope, handover_of(&id))?;
            deletions.push(id);
        }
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
    /// The listed path resolves to somewhere other than the row says.
    link: bool,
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
        let scoped;
        let value = if request.client == Client::OpenCode2 && key == "instructions" {
            scoped = opencode_instructions(request.home, value).ok_or_else(|| {
                ProjectionError::new(Reason::UnexpectedOutput, format!("{}: {key}", file.rel))
            })?;
            &scoped
        } else {
            value
        };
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

/// Rulesync registers global rules under the OS home. Resolve those same rules
/// against the account's config root before writing the instructions key.
fn opencode_instructions(home: &HomeSpec, value: &Value) -> Option<Value> {
    let paths = value
        .as_array()?
        .iter()
        .map(|entry| {
            let rel = entry.as_str()?.strip_prefix("~/")?;
            rel.strip_prefix(rows::OPENCODE_SCRATCH_RULES)?
                .strip_prefix('/')?;
            if !is_plain_relative(rel)
                || rows::classify(Client::OpenCode2, rel) != Class::File(Feature::Rules)
            {
                return None;
            }
            Some(home.place(rel)?.listed.to_str()?.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::from(paths))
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
    // Every component below the scope's base folder must be what the row says (1.1): a link
    // anywhere in between, the row's own folder or the file itself included, makes the canonical
    // path differ from the listed one.
    let below = placement
        .listed
        .strip_prefix(&placement.base)
        .unwrap_or(Path::new(""));
    let expected = canonical(&placement.base)?.join(below);
    // A link whose destination is gone cannot be resolved. That is a link all the same: it is
    // identified by the path the row lists and reported (or stops the run only when the owner
    // handed it over), never an I/O abort of the independent targets.
    let (resolved, link) = match fs.canonicalize(&placement.listed) {
        Ok(resolved) => {
            // A link whose destination is missing may resolve as a missing name on some
            // platforms, so the components are looked at as well.
            let link = resolved != expected || has_link_below(fs, &placement.base, below);
            (resolved, link)
        }
        Err(_) if has_link_below(fs, &placement.base, below) => (expected, true),
        Err(_) => return Err(ProjectionError::new(Reason::Io, draft.rel.clone())),
    };
    Ok(Placed {
        id: TargetId {
            path: resolved.to_string_lossy().into_owned(),
            key_path: draft.key_path,
        },
        feature: draft.feature,
        kind: draft.kind,
        listed: placement.listed,
        scope: placement.scope,
        link,
        hash: draft.hash,
        mode: draft.mode,
        payload: draft.payload,
    })
}

/// Whether a component of `below`, taken from `base` down, is a link (looked at, not followed).
fn has_link_below(fs: &dyn HomeFs, base: &Path, below: &Path) -> bool {
    let mut current = base.to_owned();
    below.components().any(|component| {
        current.push(component);
        fs.metadata(&current)
            .is_ok_and(|meta| meta.kind == super::fs::EntryKind::Link)
    })
}

/// Everything one scratch generation needs from the core. Scratch directories and the source
/// checkout live in ADE's own state folder, taken from the platform's paths and never from the
/// caller.
pub struct Engine<'a> {
    pub platform: &'a Platform,
    pub fs: &'a dyn HomeFs,
    pub runtime: &'a Runtime,
    pub source: &'a SourceRepo<'a>,
}

/// One owner input root as the owner approved it: the folder as listed in his configuration, and
/// the folder his approval covers. The listed path and the place it resolves to must both lie
/// under `approved`; a link retargeted elsewhere is refused.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OwnerRoot {
    pub tree: PathBuf,
    pub approved: PathBuf,
}

pub struct ProjectRequest<'a> {
    /// The account's id, as ADE makes it (a UUID): it is a path component of the scratch folder.
    pub account_id: &'a str,
    /// The number of the manifest this projection would become.
    pub n: u64,
    pub client: Client,
    pub features: &'a [Feature],
    /// The source commit.
    pub revision: &'a str,
    /// The owner's `.rulesync` folders, in the order of his input roots (1.6), when he chose the
    /// layer or an adoption for a detected Rulesync source. Each is read through the guard,
    /// copied into scratch and never written; later roots win, and ADE's own source comes first.
    pub owner_trees: &'a [OwnerRoot],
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
    /// The hash of each owner's tree as copied, in order: they are part of `projection.revision`.
    pub snapshot_hashes: Vec<String>,
    /// What the snapshots left out, by name and reason (1.6). An item of the second and later
    /// roots is prefixed `root<N>/`.
    pub left_out: Vec<RefusedItem>,
    /// Every MCP server name of the owner's trees, in any map: an ADE server of that name is left
    /// out for every client (2.5).
    pub protected: BTreeSet<String>,
}

/// An account id is a UUID as ADE writes it, so it cannot name another folder.
pub fn account_component(id: &str) -> Result<&str, ProjectionError> {
    match uuid::Uuid::parse_str(id) {
        Ok(parsed) if parsed.hyphenated().to_string() == id => Ok(id),
        _ => Err(ProjectionError::new(Reason::Io, "account id")),
    }
}

/// One run at a time per account: the scratch folder of a number is made by exactly one run.
fn account_lock(id: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::sync::{Arc, Mutex, OnceLock};
    static LOCKS: OnceLock<Mutex<BTreeMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(locks.entry(id.to_owned()).or_default())
}

impl Engine<'_> {
    /// 1.7: a fresh private scratch directory, a checkout of the revision, the pinned Rulesync,
    /// then classification and translation. Both directories are removed afterwards, and a
    /// removal that fails is an error, not a leftover. Reads only: nothing is written outside
    /// `<state>/projection-scratch/`.
    pub fn project(&self, request: &ProjectRequest<'_>) -> Result<Generated, ProjectionError> {
        let account = account_component(request.account_id)?;
        self.runtime.verify(self.fs)?;
        let lock = account_lock(account);
        let _running = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let paths = &self.platform.paths;
        let root = paths.dirs().state.join("projection-scratch");
        let account_dir = root.join(account);
        for dir in [&root, &account_dir] {
            paths
                .ensure_private_dir(dir)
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
        let mut failures = Vec::new();
        if let Err(error) = self.source.release(&checkout) {
            failures.push(format!("checkout {}", error.item.unwrap_or_default()));
        }
        if let Err(error) = std::fs::remove_dir_all(&scratch)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            failures.push("projection-scratch".to_owned());
        }
        match run {
            Ok(generated) if failures.is_empty() => Ok(generated),
            Ok(_) => Err(
                ProjectionError::new(Reason::Io, "projection-scratch cleanup")
                    .with_cleanup(&failures),
            ),
            Err(error) => Err(error.with_cleanup(&failures)),
        }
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
        let input = checkout.join(".rulesync");
        std::fs::create_dir_all(&input)
            .map_err(|_| ProjectionError::new(Reason::Io, ".rulesync"))?;
        let mut snapshots: Vec<Snapshot> = Vec::new();
        for (index, owner) in request.owner_trees.iter().enumerate() {
            snapshots.push(snapshot::take(
                self.fs,
                &owner.tree,
                &owner.approved,
                &scratch.join(snapshot::folder(index)),
            )?);
        }
        // An owner's server of a name hides ADE's server of that name for every client.
        let protected: BTreeSet<String> = snapshots
            .iter()
            .flat_map(|snapshot| snapshot.protected.iter().cloned())
            .collect();
        drop_servers(&input, &protected)?;
        cut_hooks(&input, request)?;
        // Imported rules keep their bytes in the source; Rulesync gets the front matter it needs.
        super::import::shape_rules(&input)?;

        let mut input_roots = vec![input];
        input_roots.extend(snapshots.iter().map(|snapshot| snapshot.dir.clone()));
        let plan = rulesync::generate(
            self.platform,
            self.runtime,
            &GenerateRequest {
                client: request.client,
                features: request.features,
                checkout,
                input_roots: &input_roots,
                scratch,
            },
        )?;
        let revision = snapshot::revision(request.revision, &snapshots);
        let projection = translate(
            self.fs,
            &TranslateRequest {
                account_id: request.account_id,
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
        let scratch_digest = digest_tree(self.fs, scratch)
            .map_err(|name| ProjectionError::new(Reason::Guard, name))?;
        let mut left_out = Vec::new();
        for (index, snapshot) in snapshots.iter().enumerate() {
            left_out.extend(snapshot.left_out.iter().cloned().map(|mut item| {
                if index > 0 {
                    item.item = format!("root{index}/{}", item.item);
                }
                item
            }));
        }
        Ok(Generated {
            projection,
            scratch_digest,
            snapshot_hashes: snapshots
                .into_iter()
                .map(|snapshot| snapshot.hash)
                .collect(),
            left_out,
            protected,
        })
    }
}

/// The MCP file of ADE's checkout, with the servers the owner names removed. The checkout is
/// ADE's scratch copy of its own source, so this changes nothing the owner or the repository
/// holds.
fn drop_servers(input: &Path, protected: &BTreeSet<String>) -> Result<(), ProjectionError> {
    if protected.is_empty() {
        return Ok(());
    }
    for name in ["mcp.jsonc", "mcp.json"] {
        let path = input.join(name);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Some(Value::Object(mut document)) = super::jsonc::parse(&bytes) else {
            return Err(ProjectionError::new(Reason::Source, name));
        };
        if let Some(Value::Object(servers)) = document.get_mut("mcpServers") {
            servers.retain(|server, _| !protected.contains(server));
        }
        std::fs::write(&path, canonical_json(&Value::Object(document)))
            .map_err(|_| ProjectionError::new(Reason::Io, name))?;
    }
    Ok(())
}

/// The hooks file of ADE's checkout, cut down to the hooks the owner approved for this client
/// (3.4); with none approved, or the feature off, Rulesync gets no hooks file.
fn cut_hooks(input: &Path, request: &ProjectRequest<'_>) -> Result<(), ProjectionError> {
    for name in ["hooks.jsonc", "hooks.json"] {
        let path = input.join(name);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let kept = request
            .features
            .contains(&Feature::Hooks)
            .then(|| hooks::approved_only(&bytes, request.client, &request.approvals.hooks))
            .flatten();
        match kept {
            Some(kept) => std::fs::write(&path, kept),
            None => std::fs::remove_file(&path),
        }
        .map_err(|_| ProjectionError::new(Reason::Io, name))?;
    }
    Ok(())
}
