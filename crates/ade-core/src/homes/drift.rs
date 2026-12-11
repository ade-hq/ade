//! The read-only drift check (1.9). It hashes every `ade` target of an account against the active
//! manifest and reports foreign writes. It acts on nothing: pausing, the owner's choice and the
//! resolution belong to the activation card (S11-b).

use std::path::Path;

use super::{
    Owner, Roots, TargetId, TargetKind,
    fs::HomeFs,
    hashing::{Probe, Refusal, probe},
    manifest::{Manifest, ManifestEntry},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriftKind {
    /// The content differs from the manifest, or an entry of a directory was added or changed.
    Changed,
    /// The target is gone, or it is a link at check time, which is treated as removed.
    Removed,
    /// An entry of the target was refused by the credential guard or is a link, or the target
    /// could not be read: it is paused by name and its content was never opened.
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub target: TargetId,
    pub kind: TargetKind,
    pub drift: DriftKind,
    /// The hash the manifest records.
    pub expected: String,
    /// The hash found, for a change.
    pub found: Option<String>,
    /// Entries the guard refused, by name relative to the target.
    pub refused: Vec<Refusal>,
    /// Links, by name relative to the target; the target itself when it is one.
    pub links: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Ok,
    /// At least one foreign write: the projection state of the account becomes `paused`.
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub state: State,
    pub findings: Vec<Finding>,
}

fn finding(entry: &ManifestEntry, drift: DriftKind) -> Finding {
    Finding {
        target: entry.id(),
        kind: entry.kind,
        drift,
        expected: entry.hash.clone(),
        found: None,
        refused: Vec::new(),
        links: Vec::new(),
    }
}

/// Compares the live targets the manifest lists as ADE's with their recorded hashes. Reads each
/// only after the credential guard, and never follows a link.
pub fn check(fs: &dyn HomeFs, roots: &Roots, manifest: &Manifest) -> Report {
    let mut findings = Vec::new();
    for entry in manifest
        .entries
        .iter()
        .filter(|entry| entry.owner == Owner::Ade)
    {
        let live = probe(
            fs,
            roots.for_scope(entry.scope),
            entry.kind,
            Path::new(&entry.path),
            entry.key_path.as_deref(),
        );
        match live {
            // A whole file is also compared by its mode: a permissions-only change is a foreign
            // write (1.9).
            Probe::Present { hash, mode } if hash == entry.hash && mode == entry.mode => {}
            Probe::Present { hash, .. } => findings.push(Finding {
                found: Some(hash),
                ..finding(entry, DriftKind::Changed)
            }),
            Probe::Absent => findings.push(finding(entry, DriftKind::Removed)),
            Probe::Link => findings.push(Finding {
                links: vec![entry.path.clone()],
                ..finding(entry, DriftKind::Removed)
            }),
            Probe::Blocked { refused, links } => findings.push(Finding {
                refused,
                links,
                ..finding(entry, DriftKind::Blocked)
            }),
        }
    }
    Report {
        state: if findings.is_empty() {
            State::Ok
        } else {
            State::Paused
        },
        findings,
    }
}
