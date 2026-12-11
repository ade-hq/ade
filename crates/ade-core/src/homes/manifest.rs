//! Manifests (1.6): one file per account and completed projection, written last as the commit
//! point of 1.8. A manifest holds hashes only, never content, and no size or modification time.

use std::{io::Write, path::PathBuf, sync::Arc};

use ade_platform::Paths;
use serde_json::{Value, json};

use super::{
    Approval, Owner, ProjectionError, Reason, Roots, Scope, TargetId, TargetKind,
    fs::HomeFs,
    hashing::{Probe, probe},
};

/// How many manifests of an account the core keeps besides the ones a rollback names (1.6).
pub const KEEP: usize = 5;
const FORMAT: u64 = 1;
const MANIFEST_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    /// The canonical target.
    pub path: String,
    pub kind: TargetKind,
    /// For a key target: segments from the document root.
    pub key_path: Option<Vec<String>>,
    pub hash: String,
    pub mode: Option<u32>,
    pub scope: Scope,
    pub approval: Approval,
    pub revision: String,
    pub owner: Owner,
}

impl ManifestEntry {
    pub fn id(&self) -> TargetId {
        TargetId {
            path: self.path.clone(),
            key_path: self.key_path.clone(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "kind": self.kind.name(),
            "key_path": self.key_path,
            "hash": self.hash,
            "mode": self.mode,
            "scope": self.scope.name(),
            "approval": self.approval.name(),
            "revision": self.revision,
            "owner": self.owner.name(),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let text = |name: &str| value.get(name)?.as_str().map(str::to_owned);
        let kind = match text("kind")?.as_str() {
            "file" => TargetKind::File,
            "dir" => TargetKind::Dir,
            "key" => TargetKind::Key,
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
        let mode = match value.get("mode")? {
            Value::Null => None,
            number => Some(u32::try_from(number.as_u64()?).ok()?),
        };
        Some(ManifestEntry {
            path: text("path")?,
            kind,
            key_path,
            hash: text("hash")?,
            mode,
            scope: Scope::parse(&text("scope")?)?,
            approval: Approval::parse(&text("approval")?)?,
            revision: text("revision")?,
            owner: Owner::parse(&text("owner")?)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub account_id: String,
    /// A first adoption starts at 0. Later adoptions share the projection sequence.
    pub n: u64,
    pub revision: String,
    /// The generator that produced the revision's output, `rulesync@46.0.0`.
    pub generator: String,
    pub entries: Vec<ManifestEntry>,
}

impl Manifest {
    pub fn to_json(&self) -> Value {
        json!({
            "format": FORMAT,
            "account": self.account_id,
            "n": self.n,
            "revision": self.revision,
            "generator": self.generator,
            "entries": self.entries.iter().map(ManifestEntry::to_json).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        if value.get("format")?.as_u64()? != FORMAT {
            return None;
        }
        Some(Manifest {
            account_id: value.get("account")?.as_str()?.to_owned(),
            n: value.get("n")?.as_u64()?,
            revision: value.get("revision")?.as_str()?.to_owned(),
            generator: value.get("generator")?.as_str()?.to_owned(),
            entries: value
                .get("entries")?
                .as_array()?
                .iter()
                .map(ManifestEntry::from_json)
                .collect::<Option<Vec<_>>>()?,
        })
    }

    /// The names of the MCP servers ADE itself generated into the home (an `mcpServers.<name>` or
    /// `mcp_servers.<name>` key target ADE owns). A name found in the home's own MCP map that is
    /// not here is the owner's (homes.md 2.5 "Names").
    pub fn ade_mcp_names(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| entry.owner == Owner::Ade && entry.kind == TargetKind::Key)
            .filter_map(|entry| match entry.key_path.as_deref() {
                Some([top, name]) if top == "mcpServers" || top == "mcp_servers" => {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub fn entry(&self, id: &TargetId) -> Option<&ManifestEntry> {
        self.entries.iter().find(|entry| entry.id() == *id)
    }
}

/// `<data>/projection/<account id>/<n>.json`, in ADE's own data folder.
pub struct ManifestStore {
    root: PathBuf,
    paths: Arc<dyn Paths>,
}

impl ManifestStore {
    /// `root` is `<data>/projection`.
    pub fn new(root: PathBuf, paths: Arc<dyn Paths>) -> Self {
        ManifestStore { root, paths }
    }

    fn account_dir(&self, account_id: &str) -> Result<PathBuf, ProjectionError> {
        if account_id.is_empty()
            || account_id.contains(['/', '\\', ':'])
            || account_id == "."
            || account_id == ".."
        {
            return Err(ProjectionError::new(Reason::Io, "account id"));
        }
        Ok(self.root.join(account_id))
    }

    fn file(&self, account_id: &str, n: u64) -> Result<PathBuf, ProjectionError> {
        Ok(self.account_dir(account_id)?.join(format!("{n}.json")))
    }

    /// Writes the manifest atomically: a private temporary file, flushed, then renamed.
    pub fn write(&self, manifest: &Manifest) -> Result<(), ProjectionError> {
        self.write_value(manifest, manifest.to_json())
    }

    pub fn write_adoption(
        &self,
        mut manifest: Manifest,
        inputs: &super::handover::Inputs,
    ) -> Result<Manifest, ProjectionError> {
        manifest.n = match self.list(&manifest.account_id)?.last() {
            None => 0,
            Some(n) => n
                .checked_add(1)
                .ok_or_else(|| ProjectionError::new(Reason::Io, "manifest number"))?,
        };
        let mut value = manifest.to_json();
        value["adoption"] = serde_json::to_value(inputs)
            .map_err(|_| ProjectionError::new(Reason::Io, "adoption inputs"))?;
        self.write_value(&manifest, value)?;
        Ok(manifest)
    }

    fn write_value(&self, manifest: &Manifest, value: Value) -> Result<(), ProjectionError> {
        let failed = |_| ProjectionError::new(Reason::Io, "manifest");
        let dir = self.account_dir(&manifest.account_id)?;
        self.paths.ensure_private_dir(&self.root).map_err(failed)?;
        self.paths.ensure_private_dir(&dir).map_err(failed)?;
        let target = self.file(&manifest.account_id, manifest.n)?;
        let temporary = dir.join(format!("{}.json.tmp", manifest.n));
        let _ = std::fs::remove_file(&temporary);
        let mut file = self.paths.create_private_file(&temporary).map_err(failed)?;
        let bytes = serde_json::to_vec_pretty(&value)
            .map_err(|_| ProjectionError::new(Reason::Io, "manifest"))?;
        file.write_all(&bytes)
            .map_err(|_| ProjectionError::new(Reason::Io, "manifest"))?;
        self.paths.sync_file(&file).map_err(failed)?;
        drop(file);
        self.paths
            .durable_rename(&temporary, &target)
            .map_err(failed)
    }

    pub fn read(&self, account_id: &str, n: u64) -> Result<Manifest, ProjectionError> {
        let value = self.read_value(account_id, n)?;
        Manifest::from_json(&value)
            .filter(|manifest| manifest.account_id == account_id && manifest.n == n)
            .ok_or_else(|| ProjectionError::new(Reason::Io, format!("{n}.json")))
    }

    pub fn read_adoption(
        &self,
        account_id: &str,
    ) -> Result<Option<(Manifest, super::handover::Inputs)>, ProjectionError> {
        for n in self.list(account_id)?.into_iter().rev() {
            let value = self.read_value(account_id, n)?;
            if let Some(inputs) = value.get("adoption") {
                let manifest = Manifest::from_json(&value)
                    .filter(|manifest| manifest.account_id == account_id && manifest.n == n)
                    .ok_or_else(|| ProjectionError::new(Reason::Io, format!("{n}.json")))?;
                let inputs = serde_json::from_value(inputs.clone())
                    .map_err(|_| ProjectionError::new(Reason::Io, "adoption inputs"))?;
                return Ok(Some((manifest, inputs)));
            }
        }
        Ok(None)
    }

    fn read_value(&self, account_id: &str, n: u64) -> Result<Value, ProjectionError> {
        let path = self.file(account_id, n)?;
        let fail = |_| ProjectionError::new(Reason::Io, format!("{n}.json"));
        let bytes = super::StdFs::new(Arc::clone(&self.paths))
            .read(&path, MANIFEST_LIMIT)
            .map_err(fail)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| ProjectionError::new(Reason::Io, format!("{n}.json")))
    }

    /// The numbers of the account's manifests, ascending.
    pub fn list(&self, account_id: &str) -> Result<Vec<u64>, ProjectionError> {
        let dir = self.account_dir(account_id)?;
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut numbers: Vec<u64> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                name.strip_suffix(".json")?.parse().ok()
            })
            .collect();
        numbers.sort_unstable();
        Ok(numbers)
    }

    /// The active manifest: the last completed projection.
    pub fn active(&self, account_id: &str) -> Result<Option<Manifest>, ProjectionError> {
        match self.list(account_id)?.last() {
            Some(n) => self.read(account_id, *n).map(Some),
            None => Ok(None),
        }
    }

    /// Keeps the last [`KEEP`] manifests and every number in `pinned` (the ones a rollback
    /// names); returns the numbers removed. Keep the latest adoption's input roots as well.
    pub fn prune(&self, account_id: &str, pinned: &[u64]) -> Result<Vec<u64>, ProjectionError> {
        let numbers = self.list(account_id)?;
        let keep_from = numbers.len().saturating_sub(KEEP);
        if keep_from == 0 {
            return Ok(Vec::new());
        }
        let adoption = self
            .read_adoption(account_id)?
            .map(|(manifest, _)| manifest.n);
        let mut removed = Vec::new();
        for n in &numbers[..keep_from] {
            if pinned.contains(n) || adoption == Some(*n) {
                continue;
            }
            std::fs::remove_file(self.file(account_id, *n)?)
                .map_err(|_| ProjectionError::new(Reason::Io, format!("{n}.json")))?;
            removed.push(*n);
        }
        Ok(removed)
    }
}

/// One target the owner handed over (1.5 step 5), to be recorded as manifest 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandedTarget {
    pub id: TargetId,
    pub kind: TargetKind,
    pub scope: Scope,
}

/// The adopted manifest (1.5 step 6): the chosen targets' content hashes as they are now, owner
/// `ade`, with the revision imported in step 3. It reads the live targets, each only after the
/// credential guard, and writes nothing.
pub fn adopted(
    fs: &dyn HomeFs,
    roots: &Roots,
    account_id: &str,
    revision: &str,
    generator: &str,
    handed: &[HandedTarget],
) -> Result<Manifest, ProjectionError> {
    let mut entries = Vec::new();
    for target in handed {
        let path = std::path::Path::new(&target.id.path);
        let (hash, mode) = match probe(
            fs,
            roots.for_scope(target.scope),
            target.kind,
            path,
            target.id.key_path.as_deref(),
        ) {
            Probe::Present { hash, mode } => (hash, mode),
            Probe::Absent => {
                return Err(ProjectionError::new(Reason::Io, target.id.to_string()));
            }
            Probe::Link => return Err(ProjectionError::new(Reason::Link, target.id.to_string())),
            Probe::Blocked { .. } => {
                return Err(ProjectionError::new(Reason::Guard, target.id.to_string()));
            }
        };
        entries.push(ManifestEntry {
            path: target.id.path.clone(),
            kind: target.kind,
            key_path: target.id.key_path.clone(),
            hash,
            mode,
            scope: target.scope,
            approval: Approval::Handover,
            revision: revision.to_owned(),
            owner: Owner::Ade,
        });
    }
    Ok(Manifest {
        account_id: account_id.to_owned(),
        n: 0,
        revision: revision.to_owned(),
        generator: generator.to_owned(),
        entries,
    })
}

impl Manifest {
    /// The manifest a completed projection becomes (1.8 step 4).
    pub fn from_projection(
        account_id: &str,
        n: u64,
        generator: &str,
        projection: &super::project::Projection,
    ) -> Manifest {
        Manifest {
            account_id: account_id.to_owned(),
            n,
            revision: projection.revision.clone(),
            generator: generator.to_owned(),
            entries: projection.entries(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_round_trips_through_json_and_holds_hashes_only() {
        let manifest = Manifest {
            account_id: "a1".into(),
            n: 3,
            revision: "abc".into(),
            generator: "rulesync@46.0.0".into(),
            entries: vec![
                ManifestEntry {
                    path: "/h/.claude.json".into(),
                    kind: TargetKind::Key,
                    key_path: Some(vec!["mcpServers".into(), "alpha".into()]),
                    hash: "00".into(),
                    mode: None,
                    scope: Scope::PlainHomeSidecar,
                    approval: Approval::Handover,
                    revision: "abc".into(),
                    owner: Owner::Ade,
                },
                ManifestEntry {
                    path: "/h/CLAUDE.md".into(),
                    kind: TargetKind::File,
                    key_path: None,
                    hash: "11".into(),
                    mode: Some(0o644),
                    scope: Scope::CreatedHome,
                    approval: Approval::CreatedHomeConsent,
                    revision: "abc".into(),
                    owner: Owner::Ade,
                },
            ],
        };
        let value = manifest.to_json();
        assert_eq!(Manifest::from_json(&value), Some(manifest));
        let mut keys: Vec<&String> = value["entries"][0].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "approval", "hash", "key_path", "kind", "mode", "owner", "path", "revision",
                "scope"
            ]
        );
    }
}
