use std::{collections::BTreeSet, path::Path};

use super::{TaskFault, returns::git_unavailable};
use crate::{
    git::{self, GitRunner},
    wire::tasks::{TaskFixVerificationSize, TaskReviewReceiptFiles, TaskSubject},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Coverage {
    Same,
    Carried,
    Stale,
}

pub(crate) fn coverage(
    repo: Option<(&GitRunner, &Path)>,
    reviewed: &TaskSubject,
    offered: &TaskSubject,
) -> Result<Coverage, TaskFault> {
    match (reviewed, offered) {
        (TaskSubject::Report { sha256: first, .. }, TaskSubject::Report { sha256: second, .. })
            if first == second =>
        {
            Ok(Coverage::Same)
        }
        (
            TaskSubject::Commit { base, head },
            TaskSubject::Commit {
                base: new_base,
                head: new_head,
            },
        ) => {
            if base == new_base && head == new_head {
                return Ok(Coverage::Same);
            }
            let Some((git, path)) = repo else {
                return Ok(Coverage::Stale);
            };
            let tree = git::transplant_tree(git, path, base, new_base, head)
                .map_err(|_| git_unavailable())?;
            if let git::ProjectedTree::Clean(tree) = tree
                && tree == git::commit_tree(git, path, new_head).map_err(|_| git_unavailable())?
            {
                return Ok(Coverage::Carried);
            }
            Ok(Coverage::Stale)
        }
        _ => Ok(Coverage::Stale),
    }
}

pub(super) fn report_files(
    git: &GitRunner,
    path: &Path,
    base: &str,
    head: &str,
    report: &str,
) -> Result<TaskReviewReceiptFiles, TaskFault> {
    let diff = git::review_diff(git, path, base, head).map_err(|_| git_unavailable())?;
    Ok(named_paths(diff.paths.into_iter(), report))
}

pub(super) fn named_paths(
    paths: impl Iterator<Item = String>,
    report: &str,
) -> TaskReviewReceiptFiles {
    let mut changed = 0;
    let unnamed: Vec<_> = paths
        .filter(|path| {
            changed += 1;
            !names(report, path)
        })
        .collect();
    TaskReviewReceiptFiles {
        changed,
        unnamed_count: unnamed.len() as u64,
        unnamed,
    }
}

fn names(report: &str, path: &str) -> bool {
    let path_character = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\');
    report.match_indices(path).any(|(start, matched)| {
        !report[..start]
            .chars()
            .next_back()
            .is_some_and(path_character)
            && !report[start + matched.len()..]
                .chars()
                .next()
                .is_some_and(path_character)
    })
}

pub(super) type FixDiff = (Option<TaskFixVerificationSize>, Vec<String>);

pub(super) fn fix_diff(
    git: &GitRunner,
    path: &Path,
    reviewed: &TaskSubject,
    from: &TaskSubject,
    offered: &TaskSubject,
) -> Result<FixDiff, TaskFault> {
    let TaskSubject::Commit { base, head } = offered else {
        return Ok((None, Vec::new()));
    };
    let diff = |base: &str, head: &str| {
        git::review_diff(git, path, base, head).map_err(|_| git_unavailable())
    };
    let original = match reviewed {
        TaskSubject::Commit { base, head } => {
            diff(base, head)?.paths.into_iter().collect::<BTreeSet<_>>()
        }
        TaskSubject::Report { .. } => BTreeSet::new(),
    };
    let outside = diff(base, head)?
        .paths
        .into_iter()
        .filter(|file| !original.contains(file))
        .collect();
    let size = if let TaskSubject::Commit {
        base: old_base,
        head: old_head,
    } = from
    {
        let tree = if old_base == base {
            Some(old_head.clone())
        } else {
            match git::transplant_tree(git, path, old_base, base, old_head)
                .map_err(|_| git_unavailable())?
            {
                git::ProjectedTree::Clean(tree) => Some(tree),
                git::ProjectedTree::Conflict | git::ProjectedTree::Unsupported => None,
            }
        };
        tree.map(|tree| {
            let stats = diff(&tree, head)?;
            Ok::<_, TaskFault>(TaskFixVerificationSize {
                files: stats.paths.len() as u64,
                added: stats.added,
                deleted: stats.deleted,
            })
        })
        .transpose()?
    } else {
        None
    };
    Ok((size, outside))
}
