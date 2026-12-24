//! What an agent changed in a folder and Git does not have yet (core-ipc.md 4.4.10). It only reads:
//! `git diff` writes the index that it looks at, so Git gets a private copy of it.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_platform::{CanonicalPath, Paths, file_name_from_git, open_regular_nofollow};
use serde_json::json;
use uuid::Uuid;

use super::cleanup::is_key_name;
use super::porcelain::parse_status;
use super::registry::{project, worktree};
use super::remove::check_path_issue;
use super::runner::{PATCH_BYTES, git_failure};
use super::task_diff::{
    Budget, FILES, is_recorded_folder, listed_files, patch_command, read_patch,
};
use super::{
    ComparisonReads, Error, GitContext, GitOutput, GitRunner, MergeRead, error, git, internal, now,
    platform_error, timestamp,
};
use crate::store::{ProjectRecord, WorktreeRecord};
use crate::wire::common::Timestamp;
use crate::wire::tasks::{TaskDiffFile, TaskDiffKind, TaskDiffStatus};
use crate::wire::worktrees::{ChangesArgs, ChangesResult, Omitted, State, WorktreeChange};

/// A person looks at a screen, and a `worktree.create` may hold the queue for two minutes.
const QUEUE_BOUND: Duration = Duration::from_secs(5);
/// An agent's start waits behind this read.
const READ_BOUND: Duration = Duration::from_secs(10);
pub(super) const FILE_LINES: usize = 2048;
pub(super) const FILE_BYTES: usize = 96 * 1024;
const FOLDER_FILES: usize = 64;
/// Where Git looks for a NUL to call a file binary.
const BINARY_BYTES: usize = 8000;
const COPIES: &str = "changes";
const NOT_ADE: &str = ":(top,exclude).adehq";
/// Git knows this tree without storing it, by the object format of the repository.
const EMPTY_TREE: [(&str, &str); 2] = [
    ("sha1", "4b825dc642cb6eb9a060e54bf8d69288fbee4904"),
    (
        "sha256",
        "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
    ),
];

/// Handle worktree.changes (§4.4.10).
pub(crate) fn worktree_changes(
    context: &GitContext<'_>,
    args: &ChangesArgs,
) -> Result<ChangesResult, Error> {
    read_folder(context, &args.worktree_id, read)
}

/// A registered folder while it is read.
pub(super) struct Reading<'a> {
    pub(super) runner: &'a GitRunner,
    pub(super) reads: &'a ComparisonReads,
    pub(super) project: &'a ProjectRecord,
    pub(super) tree: &'a WorktreeRecord,
    pub(super) path: &'a Path,
    pub(super) tip: &'a Tip,
    pub(super) read_at: Timestamp,
}

/// Read a folder in the turn of its repository, within the time that a person waits. What was read
/// holds only when the commit and the branch are the same afterwards.
pub(super) fn read_folder<T>(
    context: &GitContext<'_>,
    id: &str,
    content: impl FnOnce(&Reading<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    // Before the wait: a creation holds the queue while its folder is `creating`.
    let first = readable(context, id)?;
    let common = project(context, &first.project_id)?.common_dir;
    let turn = context.queue.enter_with_timeout(&common, QUEUE_BOUND)?;
    let tree = readable(context, id)?;
    let project = project(context, &tree.project_id)?;
    if !turn.matches(context.queue, &project.common_dir) {
        return Err(internal());
    }
    let runner = context.runner;
    let reads = ComparisonReads::within(READ_BOUND);
    let path = Path::new(&tree.path);
    let read = || {
        let read_at = timestamp(now());
        if !is_recorded_folder(runner, &project, &tree)? {
            return Err(not_the_checkout());
        }
        let tip = Tip::read(runner, path)?;
        let found = content(&Reading {
            runner,
            reads: &reads,
            project: &project,
            tree: &tree,
            path,
            tip: &tip,
            read_at,
        })?;
        if tip != Tip::read(runner, path)? {
            return Err(error(
                "conflict",
                "The commit or branch in the folder changed during the read",
                json!({"reason": "changed"}),
            ));
        }
        Ok(found)
    };
    read().map_err(|failure| told(failure, path))
}

fn not_the_checkout() -> Error {
    git_failure("The folder is not the registered checkout")
}

/// What a read that was cut off left behind.
pub(super) fn clear_index_copies(paths: &dyn Paths) {
    let _ = fs::remove_dir_all(paths.dirs().runtime.join(COPIES));
}

fn readable(context: &GitContext<'_>, id: &str) -> Result<WorktreeRecord, Error> {
    let tree = worktree(context, id)?;
    if tree.state != State::Ready {
        return Err(unavailable(tree.state));
    }
    check_path_issue(&tree)?;
    Ok(tree)
}

fn unavailable(state: State) -> Error {
    error(
        "conflict",
        "The folder cannot be read now",
        json!({"state": state}),
    )
}

/// The failure as the caller gets it.
fn told(mut failure: Error, path: &Path) -> Error {
    if fs::symlink_metadata(path).is_err_and(|cause| cause.kind() == io::ErrorKind::NotFound) {
        return unavailable(State::Missing);
    }
    match failure.code.as_str() {
        // A clean filter of the owner writes here too, and it was given the file.
        "git_failed" => {
            failure.details.insert("stderr_tail".into(), json!(""));
        }
        "timeout" => {
            let bound = READ_BOUND.as_millis() as u64;
            failure.details.insert("after_ms".into(), json!(bound));
        }
        _ => {}
    }
    failure
}

#[derive(PartialEq, Eq)]
pub(super) struct Tip {
    pub(super) branch: Option<String>,
    pub(super) head: Option<String>,
}

impl Tip {
    fn read(runner: &GitRunner, path: &Path) -> Result<Self, Error> {
        let symbolic = git(runner, path, &["symbolic-ref", "--quiet", "HEAD"])?;
        let branch = if symbolic.exit_code() == Some(1) {
            None
        } else {
            String::from_utf8_lossy(&symbolic.checked()?)
                .trim_end()
                .strip_prefix("refs/heads/")
                .map(str::to_owned)
        };
        let head = MergeRead { runner, path }.resolve("HEAD")?;
        Ok(Self { branch, head })
    }
}

fn read(reading: &Reading<'_>) -> Result<ChangesResult, Error> {
    let &Reading {
        runner,
        reads,
        tree,
        path,
        tip,
        ..
    } = reading;
    let (Some(root), Some(git_dir)) = (&tree.canonical_path, &tree.admin_dir) else {
        return Err(not_the_checkout());
    };
    let commit = match &tip.head {
        Some(head) => head,
        None => empty_tree(runner, path)?,
    };
    let folder = Folder {
        runner,
        reads,
        path,
        root,
        index: IndexCopy::make(runner.platform.paths.as_ref(), git_dir.as_path())?,
    };
    let mut budget = Budget::for_each_file(FILE_LINES, FILE_BYTES);
    let mut found = folder.tracked(commit, &mut budget)?;
    folder.add_new(&mut found, &mut budget)?;
    Ok(ChangesResult {
        worktree_id: tree.id.clone(),
        project_id: reading.project.id.clone(),
        branch: tip.branch.clone(),
        head: tip.head.clone(),
        merging: git_dir.as_path().join("MERGE_HEAD").exists(),
        read_at: reading.read_at.clone(),
        truncated: found.truncated || found.rows.iter().any(|row| row.file.truncated),
        files: found.rows,
        total: found.total,
    })
}

pub(super) fn empty_tree(runner: &GitRunner, path: &Path) -> Result<&'static str, Error> {
    let format = git(runner, path, &["rev-parse", "--show-object-format"])?.checked()?;
    EMPTY_TREE
        .iter()
        .find(|(name, _)| name.as_bytes() == format.trim_ascii_end())
        .map(|(_, tree)| *tree)
        .ok_or_else(|| git_failure("Git named an unknown object format"))
}

/// The folder's index under ADE's runtime folder, while one read needs it.
struct IndexCopy(PathBuf);

impl IndexCopy {
    fn make(paths: &dyn Paths, git_dir: &Path) -> Result<Self, Error> {
        let unread = |_: io::Error| git_failure("The index of the folder could not be copied");
        let copies = paths.dirs().runtime.join(COPIES);
        paths.ensure_private_dir(&copies).map_err(platform_error)?;
        // Git writes a lock and a new index beside it, so each copy has a folder.
        let copy = Self(copies.join(Uuid::now_v7().to_string()));
        paths.ensure_private_dir(&copy.0).map_err(platform_error)?;
        let mut index = match File::open(git_dir.join("index")) {
            Ok(index) => index,
            // Nothing was staged in this repository yet.
            Err(failure) if failure.kind() == io::ErrorKind::NotFound => return Ok(copy),
            Err(failure) => return Err(unread(failure)),
        };
        let written = index.metadata().and_then(|file| file.modified());
        let mut private = paths
            .create_private_file(&copy.file())
            .map_err(platform_error)?;
        io::copy(&mut index, &mut private).map_err(unread)?;
        // Git compares a file again that has the time of the index. With a later time on the copy it
        // would miss an edit made right after a commit.
        private
            .set_modified(written.map_err(unread)?)
            .map_err(unread)?;
        Ok(copy)
    }

    fn file(&self) -> PathBuf {
        self.0.join("index")
    }
}

impl Drop for IndexCopy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Found {
    rows: Vec<WorktreeChange>,
    /// None when there were too many to count.
    total: Option<u64>,
    truncated: bool,
}

struct Folder<'a> {
    runner: &'a GitRunner,
    reads: &'a ComparisonReads,
    path: &'a Path,
    root: &'a CanonicalPath,
    index: IndexCopy,
}

impl Folder<'_> {
    /// Run Git on the folder without ADE's own files and without these paths.
    fn git(&self, command: Vec<OsString>, without: &[&[u8]]) -> Result<GitOutput, Error> {
        // With a split index of the owner Git would write a shared one into the repository.
        let mut args: Vec<_> = ["-c", "core.splitIndex=false"].map(OsString::from).into();
        args.extend(command);
        args.extend(["--", ".", NOT_ADE].map(OsString::from));
        args.extend(without.iter().map(|name| {
            let mut excluded = OsString::from(":(top,exclude,literal)");
            excluded.push(file_name_from_git(name.to_vec()));
            excluded
        }));
        self.reads
            .checkout(self.runner, self.path, &self.index.file(), &args)
    }

    /// Whole names, and whether there were more than the core reads.
    fn list(&self, command: &[&str], without: &[&[u8]]) -> Result<(Vec<u8>, bool), Error> {
        let args = command.iter().map(OsString::from).collect();
        let mut bytes = self.git(args, without)?.checked()?;
        let cut = bytes.len() > PATCH_BYTES;
        if cut {
            let whole = bytes[..PATCH_BYTES].iter().rposition(|byte| *byte == 0);
            bytes.truncate(whole.map_or(0, |end| end + 1));
        }
        Ok((bytes, cut))
    }

    /// The files that Git knows: the commit against the disk.
    fn tracked(&self, commit: &str, budget: &mut Budget) -> Result<Found, Error> {
        // It leaves out what was only touched.
        let command = ["-c", "diff.autoRefreshIndex=true", "diff"];
        let compare = |without: &[&[u8]]| self.git(patch_command(&command, &[commit]), without);
        let mut output = compare(&[])?;
        let mut closed = Vec::new();
        if output.exit_code() != Some(0) {
            // Git gives up on the first file that it cannot open. Word keeps its document closed to
            // others on Windows, and the rest of the folder should still be shown.
            closed = listed_files(&output.stdout, has_key_name);
            closed.retain(|(file, _)| self.is_closed(file));
            if (1..=FILES).contains(&closed.len()) {
                let names: Vec<_> = closed
                    .iter()
                    .flat_map(|(file, _)| [&file.old_path, &file.new_path])
                    .flatten()
                    .map(String::as_bytes)
                    .collect();
                output = compare(&names)?;
            }
        }
        let patch = read_patch(&output.checked()?, budget, has_key_name)?;
        let mut found = Found {
            rows: rows(patch.files),
            total: patch.total.map(|total| total + closed.len() as u64),
            truncated: patch.truncated,
        };
        for (mut file, hidden) in closed {
            if found.rows.len() == FILES {
                found.truncated = true;
                break;
            }
            file.lines.clear();
            let reason = if hidden {
                Omitted::KeyName
            } else {
                Omitted::Unreadable
            };
            found.rows.push(row(file, Some(reason)));
        }
        Ok(found)
    }

    fn is_closed(&self, file: &TaskDiffFile) -> bool {
        let Some(name) = &file.new_path else {
            return false;
        };
        let path = self.path.join(name);
        fs::symlink_metadata(&path).is_ok_and(|found| found.is_file())
            && File::open(&path).is_err_and(|cause| cause.kind() != io::ErrorKind::NotFound)
    }

    /// The files that Git does not know and does not ignore, after the others.
    fn add_new(&self, found: &mut Found, budget: &mut Budget) -> Result<(), Error> {
        let (printed, mut uncounted) = self.list(
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--ignore-submodules=all",
                "--no-renames",
                "--untracked-files=normal",
            ],
            &[],
        )?;
        let mut folders = parse_status(&printed)?.untracked;
        folders.retain(|name| name.ends_with(b"/"));
        folders.sort_unstable();
        let folder_of = |name: &[u8]| {
            let after = folders.partition_point(|folder| folder.as_slice() <= name);
            folders[..after]
                .last()
                .map(Vec::as_slice)
                .filter(|folder| name.starts_with(folder))
        };
        let same_folder = |one: &&[u8], next: &&[u8]| {
            let folder = folder_of(one);
            folder.is_some() && folder == folder_of(next)
        };
        // `npm install` alone can print more than the core reads. Its folder is one row anyway, so
        // the list is read again without it, and the agent's other files stay in sight. The cut can
        // fall into a small folder after it, so the largest one that was read goes first.
        let mut masses: Vec<&[u8]> = Vec::new();
        let printed = loop {
            let command = ["ls-files", "--others", "--exclude-standard", "-z"];
            let (printed, cut) = self.list(&command, &masses)?;
            if !cut {
                break printed;
            }
            let read: Vec<_> = names(&printed).collect();
            let mass = read
                .chunk_by(same_folder)
                .filter(|group| group.len() > FOLDER_FILES)
                .max_by_key(|group| group.len())
                .and_then(|group| folder_of(group[0]))
                .filter(|folder| !masses.contains(folder));
            match mass {
                Some(folder) => masses.push(folder),
                None => {
                    uncounted = true;
                    break printed;
                }
            }
        };
        uncounted |= !masses.is_empty();
        let names: Vec<_> = names(&printed).collect();
        let mut total = names.len() as u64;
        // With the number of its files where a row stands for a whole folder.
        let mut entries: Vec<(&[u8], Option<Option<u64>>)> =
            masses.iter().map(|folder| (*folder, Some(None))).collect();
        for group in names.chunk_by(same_folder) {
            match folder_of(group[0]) {
                Some(folder) if group.len() > FOLDER_FILES => {
                    entries.push((folder, Some(Some(group.len() as u64))));
                }
                _ => entries.extend(group.iter().map(|name| (*name, None))),
            }
        }
        entries.sort_unstable_by_key(|(name, _)| *name);
        for (name, folder) in entries {
            if found.rows.len() == FILES {
                found.truncated = true;
                break;
            }
            self.reads.left(self.runner)?;
            if let Some(count) = folder {
                found.rows.push(WorktreeChange {
                    count,
                    ..row(added(name, budget), Some(Omitted::Folder))
                });
            } else if let Some(row) = self.new_file(name, budget) {
                found.rows.push(row);
            } else {
                total -= 1;
            }
        }
        found.truncated |= uncounted;
        found.total = found
            .total
            .filter(|_| !uncounted)
            .map(|tracked| tracked + total);
        Ok(())
    }

    /// None when the file is gone by now.
    fn new_file(&self, name: &[u8], budget: &mut Budget) -> Option<WorktreeChange> {
        let mut file = added(name, budget);
        // Git ends only a repository of its own with a slash here.
        if name.ends_with(b"/") {
            return Some(row(file, Some(Omitted::Repository)));
        }
        if has_key_name(name) {
            return Some(row(file, Some(Omitted::KeyName)));
        }
        let omitted = match self.read_new(name, &mut file, budget) {
            Ok(omitted) => omitted,
            Err(failure) if failure.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => Some(Omitted::Unreadable),
        };
        Some(row(file, omitted))
    }

    fn read_new(
        &self,
        name: &[u8],
        file: &mut TaskDiffFile,
        budget: &mut Budget,
    ) -> io::Result<Option<Omitted>> {
        let path = self.path.join(file_name_from_git(name.to_vec()));
        let found = fs::symlink_metadata(&path)?;
        let paths = self.runner.platform.paths.as_ref();
        let parent = paths
            .canonicalize(path.parent().unwrap_or(self.path))
            .map_err(io::Error::other)?;
        if !paths.is_within(self.root, &parent) {
            return Ok(Some(Omitted::Outside));
        }
        budget.begin(file);
        if found.is_symlink() {
            let target = fs::read_link(&path)?;
            let mode = b"mode 000000 -> 120000";
            budget.push(file, TaskDiffKind::Hunk, mode, [None; 2]);
            show(file, budget, target.as_os_str().as_encoded_bytes(), false);
            return Ok(None);
        }
        let opened = open_regular_nofollow(&path)?;
        let size = opened.metadata()?.len();
        let mut bytes = Vec::new();
        opened.take(FILE_BYTES as u64).read_to_end(&mut bytes)?;
        if bytes[..bytes.len().min(BINARY_BYTES)].contains(&0) {
            file.binary = true;
        } else {
            show(file, budget, &bytes, size > bytes.len() as u64);
        }
        Ok(None)
    }
}

/// The lines of a new file as Git prints them once it is staged. Of a file that was cut only the
/// whole lines are shown.
fn show(file: &mut TaskDiffFile, budget: &mut Budget, bytes: &[u8], cut: bool) {
    let text = if cut {
        let end = bytes.iter().rposition(|byte| *byte == b'\n');
        &bytes[..end.map_or(0, |end| end + 1)]
    } else {
        bytes
    };
    let lines = text.split_inclusive(|byte| *byte == b'\n');
    let range = match lines.clone().count() {
        0 => {
            file.truncated |= cut;
            return;
        }
        1 => "1".into(),
        count => format!("1,{count}"),
    };
    let header = format!("@@ -0,0 +{range} @@");
    budget.push(file, TaskDiffKind::Hunk, header.as_bytes(), [None; 2]);
    for (line, number) in lines.zip(1..) {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        budget.push(file, TaskDiffKind::Add, line, [None, Some(number)]);
    }
    if !text.ends_with(b"\n") {
        let note = br"\ No newline at end of file";
        budget.push(file, TaskDiffKind::Hunk, note, [None; 2]);
    }
    file.truncated |= cut;
}

fn names(printed: &[u8]) -> impl Iterator<Item = &[u8]> {
    printed
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
}

pub(super) fn has_key_name(path: &[u8]) -> bool {
    path.split(|byte| *byte == b'/').any(is_key_name)
}

fn added(name: &[u8], budget: &mut Budget) -> TaskDiffFile {
    let new_path = budget.path(name);
    TaskDiffFile {
        status: TaskDiffStatus::Added,
        old_path: None,
        truncated: new_path.is_none(),
        new_path,
        binary: false,
        lines: Vec::new(),
    }
}

/// The files of a comparison that was read with `has_key_name`.
pub(super) fn rows(files: Vec<(TaskDiffFile, bool)>) -> Vec<WorktreeChange> {
    let hidden =
        |(file, hidden): (TaskDiffFile, bool)| row(file, hidden.then_some(Omitted::KeyName));
    files.into_iter().map(hidden).collect()
}

fn row(file: TaskDiffFile, omitted: Option<Omitted>) -> WorktreeChange {
    WorktreeChange {
        file,
        omitted,
        count: None,
    }
}
