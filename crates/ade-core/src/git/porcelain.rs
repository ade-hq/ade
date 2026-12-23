use std::ffi::OsString;
use std::path::Path;

use super::runner::git_failure;
use super::{Error, GitOutput, GitRunner, Lock, PorcelainWorktree, git, run_git_read};

/// Read Git's worktree list from the main checkout (§4.4.2).
pub fn read_git_worktrees(
    runner: &GitRunner,
    main: &Path,
) -> Result<Vec<PorcelainWorktree>, Error> {
    let bytes = git(runner, main, &["worktree", "list", "--porcelain", "-z"])?.checked()?;
    parse_worktrees(&bytes)
}

fn parse_worktrees(bytes: &[u8]) -> Result<Vec<PorcelainWorktree>, Error> {
    let fields = bytes.strip_suffix(&[0]).ok_or_else(invalid_list)?;
    let mut listed = Vec::new();
    let mut record = None::<PorcelainWorktree>;
    let mut detached = false;
    for field in fields.split(|byte| *byte == 0) {
        if field.is_empty() {
            if let Some(mut item) = record.take() {
                if detached {
                    item.branch = None;
                }
                listed.push(item);
            }
            continue;
        }
        let mut parts = field.splitn(2, |byte| *byte == b' ');
        let label = parts.next().ok_or_else(invalid_list)?;
        let value = parts.next();
        let text = || value.map(|value| String::from_utf8_lossy(value).into_owned());
        if label == b"worktree" && record.is_none() {
            let path = value
                .filter(|path| !path.is_empty())
                .ok_or_else(invalid_list)?;
            detached = false;
            record = Some(PorcelainWorktree {
                path: path.to_vec(),
                bare: false,
                branch: None,
                head: None,
                locked: None,
                prunable: None,
            });
            continue;
        }

        let item = record.as_mut().ok_or_else(invalid_list)?;
        match label {
            b"worktree" => return Err(invalid_list()),
            b"bare" => item.bare = true,
            b"detached" => detached = true,
            b"HEAD" => {
                item.head =
                    text().filter(|head| !head.is_empty() && head.bytes().any(|b| b != b'0'))
            }
            b"branch" => {
                item.branch = value
                    .and_then(|name| name.strip_prefix(b"refs/heads/"))
                    .map(|branch| String::from_utf8_lossy(branch).into_owned())
            }
            b"locked" => item.locked = Some(Lock { reason: text() }),
            b"prunable" => item.prunable = Some(text().unwrap_or_default()),
            _ => {}
        }
    }
    if record.is_some() || listed.is_empty() || !bytes.ends_with(&[0, 0]) {
        return Err(invalid_list());
    }
    Ok(listed)
}

fn invalid_list() -> Error {
    git_failure("Git returned an incomplete worktree list")
}

#[derive(Default)]
pub(super) struct GitStatus {
    pub modified: u64,
    /// The entries among `modified` that are only absent from the folder.
    pub absent: u64,
    pub untracked: Vec<Vec<u8>>,
    pub ignored: Vec<Vec<u8>>,
    /// With `--branch`; none for a detached and an unborn checkout, as in Git's worktree list.
    pub branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
}

pub(super) fn status(runner: &GitRunner, path: &Path, args: &[&str]) -> Result<GitStatus, Error> {
    CheckoutRead {
        runner,
        path,
        record: None,
    }
    .status(args)
}

/// Git reads a checkout from inside it. One that a cut-off removal left without its `.git` file is
/// read through Git's own record of it (§4.4.9).
#[derive(Clone, Copy)]
pub(super) struct CheckoutRead<'a> {
    pub runner: &'a GitRunner,
    pub path: &'a Path,
    pub record: Option<&'a Path>,
}

impl CheckoutRead<'_> {
    pub(super) fn git(&self, args: &[&str]) -> Result<GitOutput, Error> {
        let mut command = Vec::with_capacity(args.len() + 2);
        if let Some(record) = self.record {
            for (option, path) in [("--git-dir=", record), ("--work-tree=", self.path)] {
                let mut argument = OsString::from(option);
                argument.push(path);
                command.push(argument);
            }
        }
        command.extend(args.iter().map(OsString::from));
        run_git_read(self.runner, self.path, &command)
    }

    pub(super) fn status(&self, args: &[&str]) -> Result<GitStatus, Error> {
        let mut command = vec!["status", "--porcelain=v2", "-z", "--ignore-submodules=none"];
        command.extend_from_slice(args);
        parse_status(&self.git(&command)?.checked()?)
    }

    /// The files of the index that are not in the checkout. One that a sparse checkout leaves out
    /// is not missing.
    pub(super) fn missing(&self) -> Result<Vec<OsString>, Error> {
        let bytes = self.git(&["ls-files", "--deleted", "-z"])?.checked()?;
        Ok(bytes
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| ade_platform::file_name_from_git(name.to_vec()))
            .collect())
    }

    /// Every path of the index, and whether it is a submodule.
    pub(super) fn index(&self) -> Result<Vec<(bool, Vec<u8>)>, Error> {
        let bytes = self.git(&["ls-files", "--stage", "-z"])?.checked()?;
        let mut entries = Vec::new();
        for entry in bytes
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| git_failure("Git returned an invalid index entry"))?;
            entries.push((entry.starts_with(b"160000 "), entry[tab + 1..].to_vec()));
        }
        Ok(entries)
    }
}

pub(super) fn parse_status(bytes: &[u8]) -> Result<GitStatus, Error> {
    let mut status = GitStatus::default();
    if bytes.is_empty() {
        return Ok(status);
    }
    let body = bytes
        .strip_suffix(&[0])
        .ok_or_else(|| git_failure("Git returned an incomplete status"))?;
    let mut fields = body.split(|byte| *byte == 0);
    while let Some(field) = fields.next() {
        match field {
            [b'1' | b'u', b' ', change @ ..] => {
                status.modified += 1;
                status.absent += u64::from(change.starts_with(b".D"));
            }
            [b'2', b' ', ..] => {
                status.modified += 1;
                fields
                    .next()
                    .ok_or_else(|| git_failure("Git returned an incomplete rename"))?;
            }
            [b'?', b' ', path @ ..] => status.untracked.push(path.to_vec()),
            [b'!', b' ', path @ ..] => status.ignored.push(path.to_vec()),
            [b'#', b' ', header @ ..] => {
                let named = |value: &[u8], none: &[u8]| {
                    (value != none).then(|| String::from_utf8_lossy(value).into_owned())
                };
                if let Some(head) = header.strip_prefix(b"branch.oid ") {
                    status.head = named(head, b"(initial)");
                } else if let Some(branch) = header.strip_prefix(b"branch.head ") {
                    status.branch = named(branch, b"(detached)");
                } else if let Some(upstream) = header.strip_prefix(b"branch.upstream ") {
                    status.upstream = Some(String::from_utf8_lossy(upstream).into_owned());
                } else if let Some(counts) = header.strip_prefix(b"branch.ab ") {
                    let mut parts = counts.splitn(2, |byte| *byte == b' ');
                    let (Some(ahead), Some(behind)) = (parts.next(), parts.next()) else {
                        return Err(git_failure("Git returned an invalid branch status"));
                    };
                    status.ahead = parse_count(ahead, b'+');
                    status.behind = parse_count(behind, b'-');
                }
            }
            _ => return Err(git_failure("Git returned an unknown status entry")),
        }
    }
    Ok(status)
}

fn parse_count(bytes: &[u8], prefix: u8) -> Option<u64> {
    std::str::from_utf8(bytes.strip_prefix(&[prefix])?)
        .ok()?
        .parse()
        .ok()
}
