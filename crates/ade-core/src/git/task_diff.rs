//! Compare only immutable trees in the registered object store. Paths come
//! from Git's raw NUL records, never the quoted, ambiguous patch headers.
use std::{ffi::OsString, path::Path};

use super::{
    ComparisonReads, GitRunner, MergeRead, git,
    registry::rev_path,
    review::oid,
    runner::{PATCH_BYTES, git_failure},
};
use crate::{
    store::{ProjectRecord, WorktreeRecord},
    wire::{
        common::Error,
        tasks::{TaskDiffFile, TaskDiffKind, TaskDiffLine, TaskDiffStatus, TaskTarget},
    },
};

pub(super) const FILES: usize = 128;
const LINES: usize = 8192;
const LINE_BYTES: usize = 8192;
const PATH_BYTES: usize = 4096;
// Even six JSON bytes per input byte plus 96 per line and 256 per file
// leaves room for the response envelope in the 4 MiB protocol frame.
const TEXT_BYTES: usize = 384 * 1024;
const PATCH_SETTINGS: [&str; 4] = [
    "-c",
    "core.bigFileThreshold=4m",
    "-c",
    "diff.suppressBlankEmpty=false",
];
const PATCH_FORM: [&str; 12] = [
    "--raw",
    "-z",
    "--patch",
    "--unified=3",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--ignore-submodules=none",
    "--submodule=short",
    "--find-renames=50%",
    "-l64",
];

/// A Git command that prints what `read_patch` reads.
pub(super) fn patch_command(command: &[&str], subject: &[&str]) -> Vec<OsString> {
    [&PATCH_SETTINGS, command, &PATCH_FORM, subject]
        .concat()
        .into_iter()
        .map(OsString::from)
        .collect()
}

#[derive(PartialEq, Eq)]
pub(crate) struct Comparison {
    pub(crate) base: String,
    pub(crate) head: String,
    target: Option<(String, String)>,
}

fn invalid() -> Error {
    git_failure("Git returned an invalid task comparison")
}

/// Whether the folder still is the checkout that the registry knows, by its recorded paths and Git's
/// record of it.
pub(super) fn is_recorded_folder(
    runner: &GitRunner,
    project: &ProjectRecord,
    tree: &WorktreeRecord,
) -> Result<bool, Error> {
    let paths = runner.platform.paths.as_ref();
    let main = Path::new(&project.path);
    let path = Path::new(&tree.path);
    let file_id = |path| paths.file_id(path).map_err(|_| invalid());
    Ok(
        paths.canonicalize(main).map_err(|_| invalid())? == project.canonical_path
            && file_id(main)? == project.file_id
            && file_id(project.common_dir.as_path())? == project.common_dir_file_id
            && rev_path(runner, main, "--git-common-dir")? == project.common_dir
            && rev_path(runner, path, "--git-common-dir")? == project.common_dir
            && Some(&rev_path(runner, path, "--git-dir")?) == tree.admin_dir.as_ref()
            && Some(&rev_path(runner, path, "--show-toplevel")?) == tree.canonical_path.as_ref(),
    )
}

impl Comparison {
    pub(crate) fn observe(
        runner: &GitRunner,
        project: &ProjectRecord,
        tree: &WorktreeRecord,
        branch: &str,
        target: &TaskTarget,
        stacked: Option<&str>,
    ) -> Result<Self, Error> {
        if !is_recorded_folder(runner, project, tree)? {
            return Err(invalid());
        }
        let path = Path::new(&tree.path);
        let symbolic = git(runner, path, &["symbolic-ref", "--quiet", "HEAD"])?.checked()?;
        let reference = format!("refs/heads/{branch}");
        let name = symbolic.strip_suffix(b"\n").ok_or_else(invalid)?;
        if name.strip_suffix(b"\r").unwrap_or(name) != reference.as_bytes() {
            return Err(invalid());
        }
        let repo = MergeRead { runner, path };
        let head = repo.resolve("HEAD")?.ok_or_else(invalid)?;
        if let Some(parent) = stacked {
            // A stored parent must itself be a full local commit, never a revspec.
            if oid(parent.as_bytes())? != parent || parent.len() != head.len() {
                return Err(invalid());
            }
            if repo.is_ancestor(parent, &head)? {
                return Ok(Self {
                    base: parent.into(),
                    head,
                    target: None,
                });
            }
        }
        // Match review target selection without a remote query. Validate policy
        // names as literal refs before passing them to revision resolution.
        let resolve = |name: String| -> Result<_, Error> {
            git(runner, path, &["check-ref-format", &name])?.checked()?;
            Ok(repo.resolve(&name)?.map(|tip| (name, tip)))
        };
        let tracking = match &target.remote {
            Some(remote) => resolve(format!("refs/remotes/{remote}/{}", target.branch))?,
            None => None,
        };
        let target = match tracking {
            Some(pair) => pair,
            None => resolve(format!("refs/heads/{}", target.branch))?.ok_or_else(invalid)?,
        };
        let base = repo.base(&head, &target.1)?.ok_or_else(invalid)?;
        Ok(Self {
            base,
            head,
            target: Some(target),
        })
    }

    pub(crate) fn files(
        &self,
        reads: &ComparisonReads,
        runner: &GitRunner,
        project: &ProjectRecord,
    ) -> Result<(Vec<TaskDiffFile>, bool), Error> {
        parse(&compare_trees(
            reads, runner, project, &self.base, &self.head,
        )?)
    }
}

/// What Git prints for two trees of the project's object store, for `read_patch`.
pub(super) fn compare_trees(
    reads: &ComparisonReads,
    runner: &GitRunner,
    project: &ProjectRecord,
    base: &str,
    head: &str,
) -> Result<Vec<u8>, Error> {
    let args = patch_command(&["diff-tree", "--no-commit-id", "-r"], &[base, head, "--"]);
    reads.patch(runner, project.common_dir.as_path(), &args)
}

/// What one answer can still carry.
pub(super) struct Budget {
    bytes: usize,
    lines: usize,
    file_bytes: usize,
    file_lines: usize,
    /// The bytes of the file that is read now.
    taken: usize,
}

impl Budget {
    /// With a limit for each file too, where one long file must not use up the answer.
    pub(super) fn for_each_file(file_lines: usize, file_bytes: usize) -> Self {
        Self {
            bytes: 0,
            lines: 0,
            file_bytes,
            file_lines,
            taken: 0,
        }
    }

    fn for_answer() -> Self {
        Self::for_each_file(LINES, TEXT_BYTES)
    }

    /// The lines that follow belong to this file.
    pub(super) fn begin(&mut self, file: &TaskDiffFile) {
        self.taken = file.lines.iter().map(|line| line.text.len()).sum();
    }

    pub(super) fn push(
        &mut self,
        file: &mut TaskDiffFile,
        kind: TaskDiffKind,
        text: &[u8],
        at: [Option<u32>; 2],
    ) {
        if file.truncated || file.binary {
            return;
        }
        if text.len() > LINE_BYTES
            || self.lines >= LINES
            || self.bytes + text.len() > TEXT_BYTES
            || file.lines.len() >= self.file_lines
            || self.taken + text.len() > self.file_bytes
        {
            file.truncated = true;
            return;
        }
        let Ok(text) = std::str::from_utf8(text) else {
            file.truncated = true;
            return;
        };
        self.lines += 1;
        self.bytes += text.len();
        self.taken += text.len();
        file.lines.push(TaskDiffLine {
            kind,
            old_line: at[0],
            new_line: at[1],
            text: text.into(),
        });
    }

    pub(super) fn path(&mut self, raw: &[u8]) -> Option<String> {
        if raw.is_empty() || raw.len() > PATH_BYTES || self.bytes + raw.len() > TEXT_BYTES {
            return None;
        }
        let value = std::str::from_utf8(raw).ok()?;
        self.bytes += raw.len();
        Some(value.into())
    }
}

fn field<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8], Error> {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(invalid)?;
    let (value, rest) = bytes.split_at(end);
    *bytes = &rest[1..];
    Ok(value)
}

struct RawFile {
    file: TaskDiffFile,
    /// Git renders a change of object type as deletion plus creation.
    type_change: bool,
    /// The content is not for this answer, whatever Git printed.
    hidden: bool,
}

fn raw_file(
    bytes: &mut &[u8],
    budget: &mut Budget,
    hides: fn(&[u8]) -> bool,
) -> Result<RawFile, Error> {
    let raw = field(bytes)?.strip_prefix(b":").ok_or_else(invalid)?;
    let mut fields = raw.split(|&byte| byte == b' ');
    let mut next = || {
        fields
            .next()
            .filter(|part| !part.is_empty())
            .ok_or_else(invalid)
    };
    let old = next()?;
    let new = next()?;
    let before = next()?;
    let after = next()?;
    let code = next()?;
    if fields.next().is_some()
        || [old, new]
            .iter()
            .any(|mode| mode.len() != 6 || !mode.iter().all(|byte| matches!(byte, b'0'..=b'7')))
        || [before, after]
            .iter()
            .any(|id| id.len() > 64 || !id.iter().all(u8::is_ascii_hexdigit))
    {
        return Err(invalid());
    }
    let status = match code {
        b"A" => TaskDiffStatus::Added,
        b"D" => TaskDiffStatus::Deleted,
        b"M" | b"T" => TaskDiffStatus::Modified,
        [b'R', score @ ..] if score.len() == 3 && score.iter().all(u8::is_ascii_digit) => {
            TaskDiffStatus::Renamed
        }
        _ => return Err(invalid()),
    };
    let first = field(bytes)?;
    let last = if status == TaskDiffStatus::Renamed {
        field(bytes)?
    } else {
        first
    };
    let added = status == TaskDiffStatus::Added;
    let deleted = status == TaskDiffStatus::Deleted;
    let old_path = if added { None } else { budget.path(first) };
    let new_path = if deleted { None } else { budget.path(last) };
    let truncated = (!added && old_path.is_none()) || (!deleted && new_path.is_none());
    let mut file = TaskDiffFile {
        status,
        old_path,
        new_path,
        binary: false,
        truncated,
        lines: Vec::new(),
    };
    let hidden = hides(first) || hides(last);
    if !hidden && old != new && !(added && new == b"100644" || deleted && old == b"100644") {
        let old = std::str::from_utf8(old).map_err(|_| invalid())?;
        let new = std::str::from_utf8(new).map_err(|_| invalid())?;
        budget.push(
            &mut file,
            TaskDiffKind::Hunk,
            format!("mode {old} -> {new}").as_bytes(),
            [None; 2],
        );
    }
    Ok(RawFile {
        file,
        type_change: code == b"T",
        hidden,
    })
}

/// The files that Git listed before it failed on one of them. It prints the list first.
pub(super) fn listed_files(bytes: &[u8], hides: fn(&[u8]) -> bool) -> Vec<(TaskDiffFile, bool)> {
    let mut rest = bytes;
    let mut files = Vec::new();
    while rest.starts_with(b":")
        && let Ok(raw) = raw_file(&mut rest, &mut Budget::for_answer(), hides)
    {
        files.push((raw.file, raw.hidden));
    }
    files
}

#[derive(Default)]
struct Range {
    next: u32,
    left: u32,
}

impl Range {
    fn parse(field: &str, sign: char) -> Result<Self, Error> {
        let value = field.strip_prefix(sign).ok_or_else(invalid)?;
        let (start, count) = value.split_once(',').unwrap_or((value, "1"));
        let next = start.parse::<u32>().map_err(|_| invalid())?;
        let left = count.parse::<u32>().map_err(|_| invalid())?;
        if left > 0 && next == 0 {
            return Err(invalid());
        }
        Ok(Self { next, left })
    }

    fn take(&mut self) -> Result<Option<u32>, Error> {
        self.left = self.left.checked_sub(1).ok_or_else(invalid)?;
        let number = self.next;
        self.next = number.checked_add(1).ok_or_else(invalid)?;
        Ok(Some(number))
    }
}

#[derive(Default)]
struct Hunk {
    old: Range,
    new: Range,
}

impl Hunk {
    fn pending(&self) -> bool {
        self.old.left != 0 || self.new.left != 0
    }

    fn line(
        &mut self,
        raw: &[u8],
        file: &mut TaskDiffFile,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        use TaskDiffKind::*;
        if raw.starts_with(b"@@ ") {
            if self.pending() {
                return Err(invalid());
            }
            let mut parts = raw[3..].split(|&byte| byte == b' ');
            let mut range = |sign| {
                let field = parts.next().ok_or_else(invalid)?;
                Range::parse(std::str::from_utf8(field).map_err(|_| invalid())?, sign)
            };
            self.old = range('-')?;
            self.new = range('+')?;
            if parts.next() != Some(b"@@".as_slice()) || !self.pending() {
                return Err(invalid());
            }
            budget.push(file, Hunk, raw, [None; 2]);
        } else if raw == br"\ No newline at end of file" {
            budget.push(file, Hunk, raw, [None; 2]);
        } else if self.pending() {
            let (&prefix, text) = raw.split_first().ok_or_else(invalid)?;
            let (kind, at) = match prefix {
                b' ' => (Context, [self.old.take()?, self.new.take()?]),
                b'-' => (Delete, [self.old.take()?, None]),
                b'+' => (Add, [None, self.new.take()?]),
                _ => return Err(invalid()),
            };
            budget.push(file, kind, text, at);
        } else if raw.starts_with(b"Binary files ") && raw.ends_with(b" differ") {
            file.binary = true;
            file.lines
                .retain(|line| line.kind == Hunk && line.text.starts_with("mode "));
        } else if raw.starts_with(b"@@")
            || (raw.starts_with(b"+") && !raw.starts_with(b"+++ "))
            || (raw.starts_with(b"-") && !raw.starts_with(b"--- "))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn parse(bytes: &[u8]) -> Result<(Vec<TaskDiffFile>, bool), Error> {
    let patch = read_patch(bytes, &mut Budget::for_answer(), |_| false)?;
    let files = patch.files.into_iter().map(|(file, _)| file).collect();
    Ok((files, patch.truncated))
}

pub(super) struct Patch {
    /// With whether the content was left out for its path.
    pub(super) files: Vec<(TaskDiffFile, bool)>,
    /// All files that Git listed, or none when the list itself was cut.
    pub(super) total: Option<u64>,
    pub(super) truncated: bool,
}

impl Patch {
    fn cut<'a>(files: impl IntoIterator<Item = &'a mut (TaskDiffFile, bool)>) {
        for (file, hidden) in files {
            file.truncated |= !*hidden;
        }
    }
}

/// Read what `patch_command` printed. Lines of a file whose path is hidden are dropped here.
pub(super) fn read_patch(
    bytes: &[u8],
    budget: &mut Budget,
    hides: fn(&[u8]) -> bool,
) -> Result<Patch, Error> {
    let mut read = Patch {
        files: Vec::new(),
        total: Some(0),
        truncated: false,
    };
    if bytes.is_empty() {
        return Ok(read);
    }
    let cut = bytes.len() > PATCH_BYTES;
    let mut rest = &bytes[..bytes.len().min(PATCH_BYTES)];
    let files = &mut read.files;
    let mut patches = Vec::new();
    let mut unlisted = Budget::for_answer();
    let mut count = 0;
    // Git emits all raw entries before the first patch. A cut in that
    // section means no hunk text can safely be paired with a path.
    while rest.starts_with(b":") {
        let listed = files.len() < FILES;
        let budget = if listed { &mut *budget } else { &mut unlisted };
        let raw = match raw_file(&mut rest, budget, hides) {
            Ok(raw) => raw,
            Err(_) if cut => break,
            Err(error) => return Err(error),
        };
        count += 1;
        if !listed {
            continue;
        }
        patches.push(files.len());
        if raw.type_change {
            patches.push(files.len());
        }
        files.push((raw.file, raw.hidden));
    }
    let extra = count > files.len() as u64;
    read.total = (!cut || rest.starts_with(b"\0")).then_some(count);
    if (extra || cut) && !rest.starts_with(b"\0") {
        Patch::cut(files);
        read.truncated = true;
        return Ok(read);
    }
    let patch = rest.strip_prefix(b"\0").ok_or_else(invalid)?;
    let mut patches = patches.into_iter();
    let mut current = None;
    let mut hunk = Hunk::default();
    for line in patch.split_inclusive(|&byte| byte == b'\n') {
        let Some(line) = line.strip_suffix(b"\n") else {
            if cut {
                break;
            }
            return Err(invalid());
        };
        if line.starts_with(b"diff --git ") {
            if hunk.pending() {
                return Err(invalid());
            }
            if extra && patches.len() == 0 {
                read.truncated = true;
                return Ok(read);
            }
            let next = patches.next().ok_or_else(invalid)?;
            budget.begin(&files[next].0);
            current = Some(next);
            continue;
        }
        let (file, hidden) = &mut files[current.ok_or_else(invalid)?];
        if !*hidden {
            hunk.line(line, file, budget)?;
        }
    }
    if cut {
        for index in current.into_iter().chain(patches) {
            Patch::cut(&mut files[index..=index]);
        }
    } else if current.is_none() || hunk.pending() || patches.next().is_some() {
        return Err(invalid());
    }
    read.truncated = extra || cut || files.iter().any(|(file, _)| file.truncated);
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &[u8] = b":100644 100644 1234567 7654321 M\0a b\0";

    fn patch(body: &[u8]) -> Vec<u8> {
        [RAW, b"\0diff --git a/a b b/a b\n", body].concat()
    }

    #[test]
    fn hunk_coordinates_reset_and_metadata_has_no_anchor() {
        let bytes = patch(
            b"--- a/a b\n+++ b/a b\n@@ -3,2 +3,2 @@ example\n kept\n-old\n+new\n\\ No newline at end of file\n@@ -30,0 +31 @@\n+<tag>\n",
        );
        let (files, cut) = parse(&bytes).unwrap();
        assert!(!cut);
        let lines = &files[0].lines;
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0].kind, TaskDiffKind::Hunk);
        assert_eq!(lines[1].old_line, Some(3));
        assert_eq!(lines[1].new_line, Some(3));
        assert_eq!(lines[2].old_line, Some(4));
        assert_eq!(lines[2].new_line, None);
        assert_eq!(lines[3].old_line, None);
        assert_eq!(lines[3].new_line, Some(4));
        assert_eq!(lines[4].old_line, None);
        assert_eq!(lines[4].new_line, None);
        assert_eq!(lines[6].new_line, Some(31));
        assert_eq!(lines[6].text, "<tag>");
    }

    #[test]
    fn empty_mode_only_and_unrepresentable_changes_are_distinct() {
        assert_eq!(parse(b"").unwrap(), (Vec::new(), false));
        let (files, cut) =
            parse(b":100644 100755 1234567 1234567 M\0script\0\0diff --git a/script b/script\n")
                .unwrap();
        assert!(!cut);
        assert_eq!(files[0].lines[0].text, "mode 100644 -> 100755");
        let (files, cut) =
            parse(b":100644 100644 1234567 7654321 M\0\xff\0\0diff --git a/x b/x\n").unwrap();
        assert!(cut && files[0].truncated);
        assert_eq!(files[0].old_path, None);
        assert_eq!(files[0].new_path, None);
        let (files, cut) = parse(&patch(b"@@ -0,0 +1 @@\n+\xff\n")).unwrap();
        assert!(cut && files[0].truncated && files[0].lines.len() == 1);
    }

    #[test]
    fn rejects_incomplete_records_and_inconsistent_hunks() {
        for bytes in [
            b":100644 100644 1234567 7654321 M\0path".to_vec(),
            patch(b"@@ -1 +1 @@\n-old\n"),
            patch(b"@@ -0 +1 @@\n bad\n"),
            patch(b"@@ -1 +1 @@\n+only\n+extra\n"),
            patch(b"@@ -1 +1 @@\n good\ndiff --git a/extra b/extra\n"),
        ] {
            assert!(parse(&bytes).is_err());
        }
    }

    #[test]
    fn caps_records_lines_and_escaped_response_bytes() {
        let (files, cut) = parse(&RAW.repeat(FILES + 1)).unwrap();
        assert!(cut);
        assert_eq!(files.len(), FILES);
        assert!(files.iter().all(|file| file.truncated));
        let body = format!("@@ -0,0 +1,{LINES} @@\n{}", "+x\n".repeat(LINES));
        let (files, cut) = parse(&patch(body.as_bytes())).unwrap();
        assert!(cut);
        assert_eq!(files[0].lines.len(), LINES);
        let body = format!("@@ -0,0 +1 @@\n+{}\n", "x".repeat(LINE_BYTES + 1));
        let (files, cut) = parse(&patch(body.as_bytes())).unwrap();
        assert!(cut && files[0].truncated);
        assert_eq!(files[0].lines.len(), 1);
        let body = format!("+{}\n", "\u{1}".repeat(LINE_BYTES)).repeat(64);
        let bytes = patch(format!("@@ -0,0 +1,64 @@\n{body}").as_bytes());
        let (files, cut) = parse(&bytes).unwrap();
        assert!(cut && files[0].truncated);
        assert!(serde_json::to_vec(&files).unwrap().len() < 4 * 1024 * 1024 - 1024);
        let mut bytes = patch(b"@@ -0,0 +1 @@\n+");
        bytes.resize(PATCH_BYTES + 1, b'x');
        let (files, cut) = parse(&bytes).unwrap();
        assert!(cut && files[0].truncated);
        assert_eq!(files[0].lines.len(), 1);
    }
}
