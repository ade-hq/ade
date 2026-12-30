//! Fixed project memory candidates. Only names and statuses leave discovery.

use std::{
    fs,
    io::{self, Read},
    path::{Component, Path},
};

use ade_platform::{CanonicalPath, Paths};

use super::compaction;
use crate::{
    store::control::ProjectCompactionSettings,
    wire::{
        agents::{AccountClient, AdapterRole},
        control::ControlSet,
        projects::{MemoryFile, MemoryKind, MemoryState},
    },
};

const MAX_BYTES: u64 = 1 << 20;
pub const PROJECT_FOLDERS: [&str; 3] = ["ops/", "team/", ""];
const ROLE_FOLDERS: [&str; 6] = [
    "ops",
    "team",
    ".local/agents",
    "ops/roles",
    "team/roles",
    "roles",
];
const ROLE_FILES: [(MemoryKind, &str); 4] = [
    (MemoryKind::Corrections, "CORRECTIONS.md"),
    (MemoryKind::Restart, "SESSION-STATE.md"),
    (MemoryKind::Restart, "STATE.md"),
    (MemoryKind::Restart, "RESTART.md"),
];

pub(crate) fn eligible(role: &AdapterRole) -> bool {
    role.client == AccountClient::ClaudeCode
        && role
            .control
            .as_ref()
            .is_some_and(|control| compaction::standing(control, role.standing.is_some()))
}

fn role_names(role: &AdapterRole) -> Vec<&str> {
    let mut names = vec![role.key.as_str()];
    let aliases: &[&str] = match role.control.as_ref().map(|control| control.set) {
        Some(ControlSet::Pm) => &["pm"],
        Some(ControlSet::Lead) if ["lead", "development", "dev"].contains(&role.key.as_str()) => {
            &["development", "dev"]
        }
        _ => &[],
    };
    names.extend(aliases.iter().copied().filter(|name| *name != role.key));
    names
}

fn denied() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}

fn direct_path(paths: &dyn Paths, root: &CanonicalPath, name: &str) -> io::Result<CanonicalPath> {
    let relative = Path::new(name);
    if name.is_empty()
        || name.chars().any(char::is_control)
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        || paths
            .canonicalize(root.as_path())
            .map_err(io::Error::other)?
            != *root
    {
        return Err(denied());
    }
    let mut child = root.as_path().to_owned();
    for part in relative.components() {
        child.push(part.as_os_str());
        if ade_platform::is_link(&fs::symlink_metadata(&child)?) {
            return Err(denied());
        }
    }
    let canonical = paths.canonicalize(&child).map_err(io::Error::other)?;
    if !paths.is_within(root, &canonical) {
        return Err(denied());
    }
    Ok(canonical)
}

fn screened(paths: &dyn Paths, root: &CanonicalPath, name: &str) -> Result<Vec<u8>, MemoryState> {
    let path = direct_path(paths, root, name).map_err(|_| MemoryState::Unavailable)?;
    let file = ade_platform::open_regular_canonical(&path).map_err(|_| MemoryState::Unavailable)?;
    checked_file(file)
}

pub(super) fn checked_file(mut file: fs::File) -> Result<Vec<u8>, MemoryState> {
    if file.metadata().map_err(|_| MemoryState::Unavailable)?.len() > MAX_BYTES {
        return Err(MemoryState::TooLarge);
    }

    // Keep a single bounded snapshot so checks see matches across read boundaries and
    // the hook can return excerpts from the bytes that were actually screened.
    let mut snapshot = Vec::new();
    let mut bounded = file.by_ref().take(MAX_BYTES + 1);
    let mut chunk = [0u8; 8192];
    loop {
        let count = bounded
            .read(&mut chunk)
            .map_err(|_| MemoryState::Unavailable)?;
        if count == 0 {
            break;
        }
        snapshot.extend_from_slice(&chunk[..count]);
    }
    if snapshot.len() as u64 > MAX_BYTES {
        return Err(MemoryState::TooLarge);
    }
    let text = std::str::from_utf8(&snapshot).map_err(|_| MemoryState::Unavailable)?;
    if crate::handover::filter::looks_sensitive(text) {
        return Err(MemoryState::Sensitive);
    }
    Ok(snapshot)
}

/// The source used by the hook. Never fall back to the unrestricted manual open.
pub(crate) fn snapshot(paths: &dyn Paths, root: &CanonicalPath, name: &str) -> io::Result<Vec<u8>> {
    screened(paths, root, name).map_err(|_| denied())
}

fn candidate(
    paths: &dyn Paths,
    root: &CanonicalPath,
    kind: MemoryKind,
    path: String,
) -> Option<MemoryFile> {
    let state = match screened(paths, root, &path) {
        Ok(_) => MemoryState::Suggested,
        Err(MemoryState::Unavailable) => return None,
        Err(reason) => reason,
    };
    Some(MemoryFile { kind, path, state })
}

fn configured(
    paths: &dyn Paths,
    root: &CanonicalPath,
    settings: &ProjectCompactionSettings,
    protected: &[String],
    kind: MemoryKind,
    path: &str,
) -> MemoryFile {
    let checked = if protected.iter().any(|name| name == path) {
        screened(paths, root, path)
    } else {
        compaction::open(paths, root, settings, path)
            .map_err(|_| MemoryState::Unavailable)
            .and_then(checked_file)
    };
    let state = checked.err().unwrap_or(MemoryState::Connected);
    MemoryFile {
        kind,
        path: path.to_owned(),
        state,
    }
}

pub(crate) fn project_files(
    paths: &dyn Paths,
    root: &CanonicalPath,
    settings: &ProjectCompactionSettings,
    protected: &[String],
) -> Vec<MemoryFile> {
    let mut files = Vec::new();
    for path in &settings.rule_paths {
        files.push(configured(
            paths,
            root,
            settings,
            protected,
            MemoryKind::Rules,
            path,
        ));
    }
    if let Some(path) = &settings.decisions_path {
        files.push(configured(
            paths,
            root,
            settings,
            protected,
            MemoryKind::Decisions,
            path,
        ));
    }
    let mut decisions = settings.decisions_path.is_some();
    for folder in PROJECT_FOLDERS {
        let rules = format!("{folder}TEAM.md");
        if !settings.rule_paths.contains(&rules) {
            files.extend(candidate(paths, root, MemoryKind::Rules, rules));
        }
        if !decisions
            && let Some(file) = candidate(
                paths,
                root,
                MemoryKind::Decisions,
                format!("{folder}decisions.md"),
            )
        {
            decisions = file.state == MemoryState::Suggested;
            files.push(file);
        }
    }
    files
}

pub(crate) fn role_files(
    paths: &dyn Paths,
    root: &CanonicalPath,
    settings: &ProjectCompactionSettings,
    protected: &[String],
    role: &AdapterRole,
    roster: &[AdapterRole],
) -> Vec<MemoryFile> {
    let Some(control) = role.control.as_ref().filter(|_| eligible(role)) else {
        return Vec::new();
    };
    let already = |kind| match kind {
        MemoryKind::Corrections => control.corrections_path.as_deref(),
        MemoryKind::Restart => control.restart_path.as_deref(),
        _ => None,
    };
    let mut files = Vec::new();
    for kind in [MemoryKind::Corrections, MemoryKind::Restart] {
        if let Some(path) = already(kind) {
            files.push(configured(paths, root, settings, protected, kind, path));
        }
    }
    if control.corrections_path.is_some() && control.restart_path.is_some() {
        return files;
    }
    let names: Vec<_> = role_names(role)
        .into_iter()
        .filter(|name| {
            paths.check_slug(name).is_ok()
                && !roster
                    .iter()
                    .filter(|other| other.id != role.id)
                    .any(|other| {
                        other.key.eq_ignore_ascii_case(name)
                            || (*name != role.key
                                && role_names(other)
                                    .iter()
                                    .any(|other| other.eq_ignore_ascii_case(name)))
                    })
        })
        .collect();

    // Prefer direct locations, then roles/ subfolders. Within each group a stored
    // key precedes its aliases. Two folders at the same priority need a manual choice.
    let mut chosen = None;
    for parents in [&ROLE_FOLDERS[..3], &ROLE_FOLDERS[3..]] {
        for name in &names {
            let mut matches = parents
                .iter()
                .map(|parent| format!("{parent}/{name}"))
                .filter(|folder| {
                    ROLE_FILES.iter().any(|(_, file)| {
                        direct_path(paths, root, &format!("{folder}/{file}"))
                            .is_ok_and(|file| file.as_path().is_file())
                    })
                });
            if let Some(folder) = matches.next() {
                if matches.next().is_some() {
                    return files;
                }
                chosen = Some(folder);
                break;
            }
        }
        if chosen.is_some() {
            break;
        }
    }
    let Some(folder) = chosen else { return files };
    for (kind, file) in ROLE_FILES {
        let relative = format!("{folder}/{file}");
        let absolute = root.as_path().join(&relative);
        let owned_elsewhere = roster
            .iter()
            .filter(|other| other.id != role.id)
            .any(|other| {
                other.control.as_ref().is_some_and(|control| {
                    [
                        control.corrections_path.as_deref(),
                        control.restart_path.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .any(|stored| {
                        let stored = root.as_path().join(stored);
                        if cfg!(windows) {
                            stored
                                .to_string_lossy()
                                .eq_ignore_ascii_case(&absolute.to_string_lossy())
                        } else {
                            stored == absolute
                        }
                    })
                })
            });
        if !owned_elsewhere
            && already(kind).is_none()
            && !files
                .iter()
                .any(|file| file.kind == kind && file.state == MemoryState::Suggested)
        {
            files.extend(candidate(paths, root, kind, relative));
        }
    }
    files
}
