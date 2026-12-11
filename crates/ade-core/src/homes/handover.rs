//! The read-only review and the approvals recorded before an adopted home can be projected.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    Feature, HomeFs, Owner, ProjectionError, Reason, Roots, TargetId,
    detect::Attribution,
    hashing::{Probe, probe_with_size},
    manifest::{self, HandedTarget, Manifest},
    project::{Approvals, Generated, Handover, OwnerRoot},
    rulesync::PINNED_VERSION,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inputs {
    pub source: PathBuf,
    pub source_revision: String,
    pub owner_roots: Vec<OwnerRoot>,
    pub features: Vec<String>,
    /// Generated hashes of the selected entries in manifest order, for the first activation.
    pub generated_hashes: Vec<String>,
}

impl Inputs {
    pub fn features(&self) -> Vec<Feature> {
        self.features
            .iter()
            .filter_map(|name| Feature::parse(name))
            .collect()
    }

    pub fn approvals(&self, manifest: &Manifest) -> Approvals {
        Approvals {
            handovers: manifest
                .entries
                .iter()
                .map(|entry| Handover {
                    target: entry.id(),
                    scope: entry.scope,
                })
                .collect(),
            ..Approvals::default()
        }
    }

    /// The first write must still match every selected output the owner reviewed.
    pub(super) fn verify_projection(
        &self,
        baseline: &Manifest,
        projection: &super::project::Projection,
    ) -> Result<(), ProjectionError> {
        let matches = projection.revision == baseline.revision
            && projection.deletions.is_empty()
            && projection.targets.len() == baseline.entries.len()
            && self.generated_hashes.len() == baseline.entries.len()
            && baseline
                .entries
                .iter()
                .zip(&self.generated_hashes)
                .all(|(entry, hash)| {
                    projection
                        .targets
                        .iter()
                        .any(|target| target.id == entry.id() && target.hash == *hash)
                });
        if matches {
            Ok(())
        } else {
            Err(ProjectionError::new(
                Reason::NotApproved,
                "handover output changed since review",
            ))
        }
    }
}

pub struct Review {
    pub revision: String,
    pub inputs: Inputs,
    pub targets: Vec<ReviewedTarget>,
    pub left_out: Vec<String>,
}

pub struct ReviewedTarget {
    pub target: HandedTarget,
    pub current_hash: Option<String>,
    pub mode: Option<u32>,
    pub generated_hash: Option<String>,
    pub size: Option<u64>,
    pub blocked: bool,
}

pub fn review(
    fs: &dyn HomeFs,
    roots: &Roots,
    detected: &[Attribution],
    already_owned: &[Manifest],
    generated: Generated,
    inputs: Inputs,
) -> Review {
    let mut targets = BTreeMap::new();
    for draft in generated.projection.left_to_writer {
        targets.insert(
            draft.id.clone(),
            (
                HandedTarget {
                    id: draft.id,
                    kind: draft.kind,
                    scope: draft.scope,
                },
                Some(draft.hash),
                draft.link,
            ),
        );
    }
    for found in detected
        .iter()
        .filter(|found| found.owner == Owner::External)
    {
        targets.entry(found.id.clone()).or_insert_with(|| {
            (
                HandedTarget {
                    id: found.id.clone(),
                    kind: found.kind,
                    scope: found.scope,
                },
                None,
                true,
            )
        });
    }

    let targets = targets
        .into_values()
        .map(|(target, generated_hash, linked)| {
            let path = Path::new(&target.id.path);
            let owned = already_owned
                .iter()
                .flat_map(|manifest| &manifest.entries)
                .any(|entry| entry.owner == Owner::Ade && overlaps(&entry.id(), &target.id));
            let mut current_hash = None;
            let mut mode = None;
            let mut size = None;
            if !linked && !owned {
                let (live, measured) = probe_with_size(
                    fs,
                    roots.for_scope(target.scope),
                    target.kind,
                    path,
                    target.id.key_path.as_deref(),
                );
                if let Probe::Present {
                    hash,
                    mode: live_mode,
                } = live
                {
                    current_hash = Some(hash);
                    mode = live_mode;
                    size = measured;
                }
            }
            let blocked = current_hash.is_none() || generated_hash.is_none();
            ReviewedTarget {
                target,
                current_hash,
                mode,
                generated_hash,
                size,
                blocked,
            }
        })
        .collect();

    Review {
        revision: generated.projection.revision,
        targets,
        inputs,
        left_out: generated
            .left_out
            .into_iter()
            .map(|item| format!("{} ({})", item.item, item.why.describe()))
            .collect(),
    }
}

pub fn overlaps(left: &TargetId, right: &TargetId) -> bool {
    if left.path != right.path {
        return false;
    }
    match (&left.key_path, &right.key_path) {
        (Some(left), Some(right)) => left.starts_with(right) || right.starts_with(left),
        _ => true,
    }
}

/// Live hashes and modes must still match what the owner saw. The original generator and
/// credentials are left in place. A preexisting owner of a shared target cannot be displaced.
pub fn approve(
    fs: &dyn HomeFs,
    roots: &Roots,
    account_id: &str,
    review: &Review,
    selection: &[usize],
    already_owned: &[Manifest],
) -> Result<(Manifest, Inputs), ProjectionError> {
    if selection.is_empty() {
        return Err(ProjectionError::new(Reason::NotApproved, "select targets"));
    }
    let mut handed: Vec<HandedTarget> = Vec::new();
    let mut selected = Vec::new();
    for id in selection {
        let row = review
            .targets
            .get(*id)
            .filter(|row| !row.blocked)
            .ok_or_else(|| ProjectionError::new(Reason::NotApproved, "selected target"))?;
        let owned = already_owned
            .iter()
            .flat_map(|manifest| &manifest.entries)
            .any(|entry| entry.owner == Owner::Ade && overlaps(&entry.id(), &row.target.id));
        if owned
            || handed
                .iter()
                .any(|target| overlaps(&target.id, &row.target.id))
        {
            return Err(ProjectionError::new(
                Reason::NotApproved,
                row.target.id.to_string(),
            ));
        }
        handed.push(row.target.clone());
        selected.push(row);
    }
    let manifest = manifest::adopted(
        fs,
        roots,
        account_id,
        &review.revision,
        &format!("rulesync@{PINNED_VERSION}"),
        &handed,
    )?;
    for (entry, row) in manifest.entries.iter().zip(&selected) {
        if row.current_hash.as_deref() != Some(entry.hash.as_str()) || row.mode != entry.mode {
            return Err(ProjectionError::new(
                Reason::NotApproved,
                entry.id().to_string(),
            ));
        }
    }
    let mut inputs = review.inputs.clone();
    inputs.generated_hashes = selected
        .iter()
        .filter_map(|row| row.generated_hash.clone())
        .collect();
    Ok((manifest, inputs))
}

/// The account row must already be committed as `ade` and its adoption manifest durable.
pub trait FirstProjection {
    fn start(&self, baseline: &Manifest, inputs: &Inputs);
}
