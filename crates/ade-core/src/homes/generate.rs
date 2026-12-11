//! The production side of a projector: the scratch generation of a revision through the engine
//! (1.7), with the Codex targets ADE composes itself (3.2, 2.5), and «Взять изменения в источник»
//! for skill directories (1.9).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use super::{
    Client, Feature, ProjectionError, Reason, TargetKind, catalogue,
    catalogue::CatalogueRecord,
    codex_hooks,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::FILE_LIMIT,
    manifest::Manifest,
    project::{Approvals, Engine, OwnerRoot, ProjectRequest, Projection},
    projector::{Generate, Import, PausedTarget},
    rows::HomeSpec,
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
}

impl Generate for EngineGenerator<'_> {
    fn generate(
        &self,
        revision: &str,
        n: u64,
        active: Option<&Manifest>,
    ) -> Result<Projection, ProjectionError> {
        // A revision is the source commit, plus the hash of each owner's tree it read; the trees
        // are read again as they are now (1.6).
        let commit = revision.split('+').next().unwrap_or(revision);
        let generated = self.engine.project(&ProjectRequest {
            account_id: self.account_id,
            n,
            client: self.client,
            features: self.features,
            revision: commit,
            owner_trees: self.owner_trees,
            home: self.home,
            approvals: self.approvals,
            active,
        })?;
        let mut projection = generated.projection;
        if self.client == Client::Codex {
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
                self.catalogue,
                &generated.protected,
            )?;
        }
        Ok(projection)
    }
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
        out: &mut Vec<(String, Vec<u8>)>,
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
                    out.push((relative, bytes));
                }
                EntryKind::Dir => self.files(&path, &format!("{relative}/"), out)?,
                EntryKind::Link => return Err(ProjectionError::new(Reason::Link, relative)),
                EntryKind::Other => return Err(ProjectionError::new(Reason::Guard, relative)),
            }
        }
        Ok(())
    }

    fn skill_name<'t>(&self, target: &'t PausedTarget) -> Option<&'t str> {
        let path = Path::new(&target.target.path);
        (target.kind == TargetKind::Dir
            && path.parent() == Some(self.home.join("skills").as_path()))
        .then(|| path.file_name()?.to_str())
        .flatten()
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
            if target.found != Some(super::journal::Content::Absent) {
                self.files(Path::new(&target.target.path), &prefix, &mut live)?;
            }
            let mut existing = Vec::new();
            source_files(&self.source.dir().join(&prefix), &prefix, &mut existing);
            change.remove.extend(
                existing
                    .into_iter()
                    .filter(|path| live.iter().all(|(listed, _)| listed != path)),
            );
            change.put.extend(live);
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
