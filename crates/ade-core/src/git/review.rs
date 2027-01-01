use std::{collections::BTreeMap, ffi::OsString, path::Path};

use super::{GitRunner, run_git_read, runner::git_failure};
use crate::wire::common::Error;

pub(super) fn oid(bytes: &[u8]) -> Result<String, Error> {
    let value = String::from_utf8_lossy(bytes);
    let value = value.trim_end();
    if matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(value.into())
    } else {
        Err(git_failure("Git returned an invalid object ID"))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProjectedTree {
    Clean(String),
    Conflict,
    Unsupported,
}

pub(crate) fn transplant_tree(
    git: &GitRunner,
    path: &Path,
    old_base: &str,
    new_base: &str,
    head: &str,
) -> Result<ProjectedTree, Error> {
    let output = run_git_read(
        git,
        path,
        &[
            "merge-tree".into(),
            "--write-tree".into(),
            format!("--merge-base={old_base}").into(),
            new_base.into(),
            head.into(),
        ],
    )?;
    match output.exit_code() {
        Some(0) => oid(&output.stdout).map(ProjectedTree::Clean),
        // A conflict, or a Git version without --merge-base.
        Some(1) => Ok(ProjectedTree::Conflict),
        Some(129) => Ok(ProjectedTree::Unsupported),
        _ => Err(git_failure(
            "Git could not project the reviewed change onto the new base",
        )),
    }
}

pub(crate) fn commit_tree(git: &GitRunner, path: &Path, head: &str) -> Result<String, Error> {
    oid(&run_git_read(
        git,
        path,
        &[
            "rev-parse".into(),
            "--verify".into(),
            format!("{head}^{{tree}}").into(),
        ],
    )?
    .checked()?)
}

#[derive(Default)]
pub(crate) struct ReviewDiff {
    pub(crate) paths: Vec<String>,
    pub(crate) added: u64,
    pub(crate) deleted: u64,
}

pub(crate) fn review_diff(
    git: &GitRunner,
    path: &Path,
    base: &str,
    head: &str,
) -> Result<ReviewDiff, Error> {
    let args = [
        "diff",
        "--numstat",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        base,
        head,
        "--",
    ];
    let bytes = run_git_read(git, path, &args.map(OsString::from))?.checked()?;
    let mut diff = ReviewDiff::default();
    for entry in bytes
        .strip_suffix(&[0])
        .unwrap_or(&bytes)
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let mut fields = entry.splitn(3, |byte| *byte == b'\t');
        let mut count = || {
            let value = fields.next()?;
            if value == b"-" {
                Some(0)
            } else {
                std::str::from_utf8(value).ok()?.parse::<u64>().ok()
            }
        };
        let (Some(added), Some(deleted), Some(path)) = (count(), count(), fields.next()) else {
            return Err(git_failure("Git returned invalid diff statistics"));
        };
        diff.added += added;
        diff.deleted += deleted;
        diff.paths.push(String::from_utf8_lossy(path).into_owned());
    }
    Ok(diff)
}

/// Git records both modes and object IDs for each changed path.
pub(crate) type ReviewManifest = BTreeMap<String, String>;

pub(crate) fn review_manifest(
    git: &GitRunner,
    path: &Path,
    base: &str,
    head: &str,
) -> Result<ReviewManifest, Error> {
    let args = [
        "diff",
        "--raw",
        "-z",
        "--no-abbrev",
        "--no-renames",
        "--no-ext-diff",
        "--no-relative",
        "--ignore-submodules=none",
        base,
        head,
        "--",
    ];
    let bytes = run_git_read(git, path, &args.map(OsString::from))?.checked()?;
    if bytes.is_empty() {
        return Ok(ReviewManifest::new());
    }
    let invalid = || git_failure("Git returned an invalid review path");
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
    let mut fields = text.strip_suffix('\0').ok_or_else(invalid)?.split('\0');
    let mut manifest = ReviewManifest::new();
    while let Some(record) = fields.next() {
        let path = fields
            .next()
            .filter(|path| !path.is_empty())
            .ok_or_else(invalid)?;
        if !record.starts_with(':') || manifest.insert(path.into(), record.into()).is_some() {
            return Err(invalid());
        }
    }
    Ok(manifest)
}
