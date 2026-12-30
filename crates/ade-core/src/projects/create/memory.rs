//! The files covered by Create's plan and written before starts in a new checkout.

use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

use ade_platform::{CanonicalPath, Paths};

use crate::wire::{
    agents::AccountClient,
    control::ControlSet,
    projects::{CreateRole, MemoryKind, PlanMemoryFile},
};

const RULES: &str = "# Team rules\n\nRecord project-wide working agreements here.\n";
const CORRECTIONS: &str =
    "# Corrections\n\nAppend the owner's corrections and the rule to follow next time.\n";
const RESTART: &str = "# Current work\n\n## Done\n\n## In progress\n\n## Next\n";

pub(super) fn plan(roles: &[&CreateRole]) -> Vec<PlanMemoryFile> {
    let eligible = roles.iter().filter(|role| {
        role.client == AccountClient::ClaudeCode
            && (role.standing.is_some()
                || !matches!(
                    ControlSet::for_owner_key(&role.key),
                    ControlSet::Worker | ControlSet::Reviewer
                ))
    });
    let mut files = Vec::new();
    for role in eligible {
        files.extend(
            [
                (MemoryKind::Corrections, "CORRECTIONS.md", CORRECTIONS),
                (MemoryKind::Restart, "SESSION-STATE.md", RESTART),
            ]
            .map(|(kind, file, contents)| PlanMemoryFile {
                path: format!("team/{}/{file}", role.key),
                contents: contents.into(),
                kind,
                role_key: Some(role.key.clone()),
            }),
        );
    }
    if !files.is_empty() {
        files.insert(
            0,
            PlanMemoryFile {
                path: "team/TEAM.md".into(),
                contents: RULES.into(),
                kind: MemoryKind::Rules,
                role_key: None,
            },
        );
    }
    files
}

fn directory(paths: &dyn Paths, root: &CanonicalPath, path: &Path, create: bool) -> io::Result<()> {
    if create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(cause) if cause.kind() == io::ErrorKind::AlreadyExists => {}
            Err(cause) => return Err(cause),
        }
    }
    let meta = fs::symlink_metadata(path)?;
    let actual = paths.canonicalize(path).map_err(io::Error::other)?;
    if !meta.is_dir()
        || ade_platform::is_link(&meta)
        || !paths.is_within(root, &actual)
        || actual.as_path() != path
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn write(
    paths: &dyn Paths,
    root: &CanonicalPath,
    planned: &PlanMemoryFile,
    entered: bool,
    done: bool,
) -> io::Result<()> {
    use std::path::Component;

    let relative = Path::new(&planned.path);
    if planned.path.is_empty()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut entries = relative.components().peekable();
    let mut target = root.as_path().to_owned();
    directory(paths, root, &target, false)?;
    while let Some(part) = entries.next() {
        target.push(part.as_os_str());
        if entries.peek().is_none() {
            break;
        }
        directory(paths, root, &target, !done)?;
    }
    if !done {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut file) => {
                let canonical = paths.canonicalize(&target).map_err(io::Error::other)?;
                if canonical.as_path() != target {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                ade_platform::verify_open_regular(&file, &canonical)?;
                file.write_all(planned.contents.as_bytes())?;
                return file.sync_all();
            }
            Err(cause) if entered && cause.kind() == io::ErrorKind::AlreadyExists => {}
            Err(cause) => return Err(cause),
        }
    }
    // A retry can finish a journal entry after a complete exclusive write. A
    // changed or partial file is left for the owner, including on a resumed run.
    let canonical = paths.canonicalize(&target).map_err(io::Error::other)?;
    if canonical.as_path() != target {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let expected = planned.contents.as_bytes();
    let mut existing = Vec::new();
    ade_platform::open_regular_canonical(&canonical)?
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut existing)?;
    if existing == expected {
        Ok(())
    } else {
        Err(io::ErrorKind::AlreadyExists.into())
    }
}
