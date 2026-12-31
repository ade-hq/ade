use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::Instant,
};

use ade_platform::{Paths, is_link, open_regular_nofollow};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    git::GitRunner,
    ipc::error,
    store::HandoverRecord,
    wire::{
        agents::{AdapterHandoverFile, HandoverReadResult},
        common::{Error, ErrorCode},
    },
};

use super::git_part::ReadGit;

pub const FILE_LIMIT: usize = 32 * 1024;
pub const PACK_LIMIT: usize = 192 * 1024;
pub(crate) type Files = BTreeMap<String, String>;

pub(crate) fn wire_files(files: Files) -> Vec<AdapterHandoverFile> {
    files
        .into_iter()
        .map(|(name, text)| AdapterHandoverFile { name, text })
        .collect()
}

pub(crate) fn digest(files: &Files) -> String {
    let mut hash = Sha256::new();
    for (name, text) in files {
        hash.update(name);
        hash.update([0]);
        hash.update(text.len().to_string());
        hash.update([0]);
        hash.update(text);
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && !is_link(&metadata) {
        Ok(())
    } else {
        Err(io::Error::other("expected a real directory"))
    }
}

pub(crate) fn ensure_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => directory(path),
        Err(error) => Err(error),
    }
}

// The worktree root is chosen by the store. Check every component below it.
pub(super) fn regular(root: &Path, relative: &Path) -> io::Result<File> {
    let mut path = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(io::Error::other("invalid relative path"));
        };
        path.push(name);
        if components.peek().is_some() {
            directory(&path)?;
        }
    }
    open_regular_nofollow(&path)
}

/// The paths created at admission. The lifecycle serializes writes for one id.
pub struct PackPaths {
    pub pack: PathBuf,
    pub state: PathBuf,
}

fn pack_not_ignored() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Git does not ignore the handover folder",
        false,
        serde_json::json!({"reason": "pack_not_ignored"}),
    )
}

pub(crate) fn check_untracked(git: ReadGit<'_>, relative: &str) -> io::Result<()> {
    if git
        .required(&["ls-files", "-z", "--", relative])
        .is_ok_and(|out| out.is_empty())
    {
        Ok(())
    } else {
        Err(io::Error::other("path is tracked or Git is unavailable"))
    }
}

pub(crate) fn prepare_adehq(root: &Path) -> io::Result<()> {
    ensure_directory(&root.join(".adehq"))?;
    let relative = Path::new(".adehq/.gitignore");
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(relative))
    {
        Ok(mut file) => file.write_all(b"*\n"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            regular(root, relative).map(drop)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn check_ignored(git: ReadGit<'_>, relative: &str) -> io::Result<()> {
    if git
        .run(&["check-ignore", "-q", "--", relative])
        .is_ok_and(|out| out.exit_code() == Some(0))
    {
        Ok(())
    } else {
        Err(io::Error::other(
            "path is not ignored or Git is unavailable",
        ))
    }
}

impl PackPaths {
    /// Prepare the ignore rule before admission. No pack or state directory is created yet.
    pub fn prepare(
        runner: &GitRunner,
        root: &Path,
        state: &Path,
        id: Uuid,
        deadline: Instant,
    ) -> Result<Self, Error<ErrorCode>> {
        let git = ReadGit {
            runner,
            root,
            deadline,
        };
        check_untracked(git, ".adehq").map_err(|_| pack_not_ignored())?;
        prepare_adehq(root).map_err(|_| pack_not_ignored())?;
        let relative = format!(".adehq/handover/{id}");
        let main = format!("{relative}/handover.md");
        check_ignored(git, &main).map_err(|_| pack_not_ignored())?;
        Ok(Self {
            pack: root.join(relative),
            state: state.join("handovers").join(id.to_string()),
        })
    }

    pub fn admit(&self, paths: &dyn Paths, owner_note: Option<&str>) -> io::Result<()> {
        ensure_directory(
            self.pack
                .parent()
                .ok_or_else(|| io::Error::other("invalid pack path"))?,
        )?;
        fs::create_dir(&self.pack)?;
        let result = (|| {
            let parent = self
                .state
                .parent()
                .ok_or_else(|| io::Error::other("invalid state path"))?;
            paths.ensure_private_dir(parent).map_err(io::Error::other)?;
            fs::create_dir(&self.state)?;
            if let Err(error) = paths.ensure_private_dir(&self.state) {
                let _ = fs::remove_dir(&self.state);
                return Err(io::Error::other(error));
            }
            if let Some(text) = owner_note {
                let written = paths
                    .create_private_file(&self.state.join("owner_note.md"))
                    .map_err(io::Error::other)
                    .and_then(|mut file| file.write_all(text.as_bytes()));
                if written.is_err() {
                    let _ = self.remove_state();
                    return written;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = remove_pack(&self.pack);
        }
        result
    }

    /// Delete the state texts at settlement. The retained pack is independent.
    pub(crate) fn reset(&self) -> io::Result<()> {
        remove_pack(&self.pack)?;
        let parent = self
            .pack
            .parent()
            .ok_or_else(|| io::Error::other("invalid pack path"))?;
        let root = parent
            .parent()
            .ok_or_else(|| io::Error::other("invalid pack root"))?;
        ensure_directory(root)?;
        ensure_directory(parent)?;
        fs::create_dir(&self.pack)
    }

    pub fn remove_state(&self) -> io::Result<()> {
        remove_pack(&self.state)
    }
}

pub(crate) fn read_text(dir: &Path, name: &str, limit: usize) -> io::Result<String> {
    directory(dir)?;
    let mut text = String::new();
    regular(dir, Path::new(name))?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)?;
    if text.len() > limit {
        return Err(io::Error::other("handover text exceeds its bound"));
    }
    Ok(text)
}

fn create_file(path: &Path, text: &str) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(text.as_bytes())
}

pub(super) fn write(pack: &Path, files: &Files) -> io::Result<()> {
    if !matches!(pack_directory(pack), Directory::Present) {
        return Err(io::Error::other("pack directory is unavailable"));
    }
    if files.keys().any(|name| name.starts_with("instructions/")) {
        fs::create_dir(pack.join("instructions"))?;
    }
    for (name, text) in files {
        create_file(&pack.join(name), text)?;
    }
    Ok(())
}

/// remove_dir_all removes nested links themselves. Check the parent chain as well
/// so replacing .adehq or handover with a link cannot redirect deletion.
pub fn remove_pack(pack: &Path) -> io::Result<()> {
    let parent = pack
        .parent()
        .ok_or_else(|| io::Error::other("invalid handover path"))?;
    let grandparent = parent
        .parent()
        .ok_or_else(|| io::Error::other("invalid handover root"))?;
    match directory(grandparent).and_then(|()| directory(parent)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::remove_dir_all(pack) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The store returns a role's rows oldest first. Return the rows whose pack flag
/// can be cleared with the rest of settlement after the directories are gone.
pub fn prune_packs(rows: &[HandoverRecord]) -> io::Result<Vec<&HandoverRecord>> {
    let expired = rows.iter().rev().filter(|row| row.pack_kept).skip(3);
    expired
        .map(|row| {
            remove_pack(Path::new(&row.pack_dir))?;
            Ok(row)
        })
        .collect()
}

pub(crate) fn remove_role_packs(store: &mut crate::store::Store, role_id: &str) {
    if let Ok(rows) = store.handovers_of(role_id) {
        for mut row in rows.into_iter().filter(|row| row.pack_kept) {
            if remove_pack(Path::new(&row.pack_dir)).is_ok() {
                row.pack_kept = false;
                let _ = store.apply(&[crate::store::Change::PutHandover(&row)]);
            }
        }
    }
}

enum Directory {
    Missing,
    Invalid,
    Present,
}

fn pack_directory(pack: &Path) -> Directory {
    let Some(parent) = pack.parent() else {
        return Directory::Invalid;
    };
    let Some(grandparent) = parent.parent() else {
        return Directory::Invalid;
    };
    let result = directory(grandparent)
        .and_then(|()| directory(parent))
        .and_then(|()| directory(pack));
    match result {
        Ok(()) => Directory::Present,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Directory::Missing,
        Err(_) => Directory::Invalid,
    }
}

/// One pass binds the displayed snapshot to its digest, even when it changed.
pub fn read_pack(row: &HandoverRecord, text: bool) -> HandoverReadResult {
    let mut result = HandoverReadResult {
        handover_id: row.id.clone(),
        parts: row.parts.clone(),
        pack_sha256: None,
        changed: false,
        pack_kept: false,
        files: None,
    };
    if !row.pack_kept {
        return result;
    }
    let pack = Path::new(&row.pack_dir);
    let mut files = Files::new();
    match pack_directory(pack) {
        Directory::Missing => return result,
        Directory::Invalid => result.changed = true,
        Directory::Present => {
            let mut bytes = 0;
            if collect(pack, None, &mut files, &mut bytes, &mut result.changed).is_err() {
                result.changed = true;
            }
        }
    }
    let actual = digest(&files);
    result.changed |= row.pack_sha256.as_deref() != Some(&actual);
    result.pack_kept = true;
    result.pack_sha256 = Some(actual);
    result.files = text.then(|| wire_files(files));
    result
}

fn collect(
    root: &Path,
    folder: Option<&str>,
    files: &mut Files,
    bytes: &mut usize,
    changed: &mut bool,
) -> io::Result<()> {
    for entry in fs::read_dir(folder.map_or_else(|| root.to_owned(), |folder| root.join(folder)))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            *changed = true;
            continue;
        };
        if folder.is_none() && name == "instructions" && directory(&entry.path()).is_ok() {
            collect(root, Some(name), files, bytes, changed)?;
            continue;
        }
        let name = folder.map_or_else(|| name.to_owned(), |folder| format!("{folder}/{name}"));
        let Ok(file) = regular(root, Path::new(&name)) else {
            *changed = true;
            continue;
        };
        if files.len() == 64 {
            return Err(io::Error::other("pack file count exceeds its bound"));
        }
        let remaining = FILE_LIMIT.min(PACK_LIMIT - *bytes);
        let mut text = Vec::new();
        file.take(remaining as u64 + 1).read_to_end(&mut text)?;
        if text.len() > remaining {
            return Err(io::Error::other("pack size limit exceeded"));
        }
        if let Ok(text) = String::from_utf8(text) {
            *bytes += text.len();
            files.insert(name, text);
        } else {
            *changed = true;
        }
    }
    Ok(())
}
