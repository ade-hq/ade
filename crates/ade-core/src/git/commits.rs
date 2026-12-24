//! What the commits in a folder changed that are not handed in yet (core-ipc.md 4.4.11). Only
//! committed trees take part: the index and the files of the folder are not looked at.

use super::changes::{FILE_BYTES, FILE_LINES, Reading, empty_tree, read_folder, rows};
use super::review::oid;
use super::runner::git_failure;
use super::task_diff::{Budget, compare_trees, read_patch};
use super::{Error, GitContext, GitOutput, MergeRead, git, store_error};
use crate::store::tasks::FolderHeads;
use crate::tasks::policy::default_target;
use crate::wire::tasks::TaskTarget;
use crate::wire::worktrees::{CommitsArgs, CommitsResult, CommitsSince};

/// Handle worktree.commits (§4.4.11).
pub(crate) fn worktree_commits(
    context: &GitContext<'_>,
    args: &CommitsArgs,
) -> Result<CommitsResult, Error> {
    read_folder(context, &args.worktree_id, |folder| {
        let (policy, heads) = {
            let store = context.store()?;
            (
                store.task_policy(&folder.project.id).map_err(store_error)?,
                store.folder_heads(&folder.tree.id).map_err(store_error)?,
            )
        };
        let target = match policy {
            Some(policy) => policy.target,
            None => default_target(folder.project, folder.has_origin()?),
        };
        read(folder, &target, &heads)
    })
}

fn read(
    folder: &Reading<'_>,
    target: &TaskTarget,
    heads: &FolderHeads,
) -> Result<CommitsResult, Error> {
    // A folder on the target branch is compared with what the remote has of it.
    let on_target = folder.tip.branch.as_ref() == Some(&target.branch);
    let mut result = CommitsResult {
        worktree_id: folder.tree.id.clone(),
        project_id: folder.project.id.clone(),
        branch: folder.tip.branch.clone(),
        head: folder.tip.head.clone(),
        target: match &target.remote {
            Some(remote) if on_target => format!("{remote}/{}", target.branch),
            _ => target.branch.clone(),
        },
        base: None,
        since: None,
        includes_handed_in: false,
        commits: 0,
        read_at: folder.read_at.clone(),
        files: Vec::new(),
        total: Some(0),
        truncated: false,
    };
    let Some(head) = &folder.tip.head else {
        return Ok(result);
    };
    folder.git(&["update-ref", "refs/ade/read", head])?;
    let start = folder.start(head, &folder.target_tips(target, on_target)?, heads)?;
    result.since = Some(start.since);
    result.includes_handed_in = start.includes_handed_in;
    if start.base.as_ref() != Some(head) {
        result.commits = match (&start.base, start.since) {
            (Some(base), CommitsSince::Branch | CommitsSince::HandedIn) => {
                folder.count(base, head)?
            }
            _ => 1,
        };
        let base = match &start.base {
            Some(base) => base,
            None => empty_tree(folder.runner, folder.path)?,
        };
        let bytes = compare_trees(folder.reads, folder.runner, folder.project, base, head)?;
        let mut budget = Budget::for_each_file(FILE_LINES, FILE_BYTES);
        let patch = read_patch(&bytes, &mut budget, |_| false)?;
        result.files = rows(patch.files);
        result.total = patch.total;
        result.truncated = patch.truncated;
    }
    result.base = start.base;
    Ok(result)
}

/// Where the comparison starts.
struct Start {
    /// None for the first commit of a history.
    base: Option<String>,
    since: CommitsSince,
    includes_handed_in: bool,
}

impl Reading<'_> {
    fn git(&self, args: &[&str]) -> Result<GitOutput, Error> {
        git(self.runner, self.path, args)
    }

    fn has_origin(&self) -> Result<bool, Error> {
        let output = self.git(&["remote", "get-url", "origin"])?;
        if output.exit_code() == Some(2) {
            return Ok(false);
        }
        output.checked().map(|_| true)
    }

    /// The commits of the target branch, here and as last fetched.
    fn target_tips(&self, target: &TaskTarget, on_target: bool) -> Result<Vec<String>, Error> {
        let local = (!on_target).then(|| format!("refs/heads/{}", target.branch));
        let fetched = target
            .remote
            .as_ref()
            .map(|remote| format!("refs/remotes/{remote}/{}", target.branch));
        let names: Vec<_> = local.into_iter().chain(fetched).collect();
        // Without a pattern Git would list every ref.
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)"];
        args.extend(names.iter().map(String::as_str));
        let listed = self.git(&args)?.checked()?;
        // A pattern also matches the refs below a folder of that name.
        String::from_utf8_lossy(&listed)
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(_, name)| names.iter().any(|wanted| wanted == name))
            .map(|(commit, _)| oid(commit.as_bytes()))
            .collect()
    }

    /// The rule of §4.4.11: the merge base of `head` with all known points taken together.
    fn start(&self, head: &str, target: &[String], heads: &FolderHeads) -> Result<Start, Error> {
        let handed_in = heads.handed_in.iter().map(|(commit, _)| commit);
        let points: Vec<_> = target
            .iter()
            .chain(handed_in)
            .chain(&heads.below)
            // A stored commit must itself be a full one, never a revspec.
            .filter(|commit| commit.len() == head.len() && oid(commit.as_bytes()).is_ok())
            .map(String::as_str)
            .collect();
        let mut known = self.known(&points)?;
        let bases = self.nearest(head, &known)?;
        let start = match bases.as_slice() {
            [] => {
                let repo = MergeRead {
                    runner: self.runner,
                    path: self.path,
                };
                Start {
                    base: repo.resolve(&format!("{head}^1"))?,
                    since: CommitsSince::LastCommit,
                    includes_handed_in: false,
                }
            }
            [base] => Start {
                base: heads
                    .handed_in
                    .iter()
                    .find(|(_, open)| *open)
                    .map(|(commit, _)| commit.clone())
                    .or_else(|| Some(base.clone())),
                since: if heads.handed_in.iter().any(|(commit, _)| commit == base) {
                    CommitsSince::HandedIn
                } else {
                    CommitsSince::Branch
                },
                includes_handed_in: false,
            },
            // The target was merged in after the hand-in. From the handed-in commit its changes
            // would be shown as the agent's.
            [first, ..] => {
                known.retain(|commit| target.contains(commit));
                let from_target = self.nearest(head, &known)?.into_iter().next();
                Start {
                    base: bases
                        .iter()
                        .find(|base| heads.handed_in.iter().any(|(commit, _)| commit == *base))
                        .cloned()
                        .or(from_target)
                        .or_else(|| Some(first.clone())),
                    since: CommitsSince::Branch,
                    includes_handed_in: heads
                        .handed_in
                        .iter()
                        .any(|(commit, open)| *open && bases.contains(commit)),
                }
            }
        };
        Ok(start)
    }

    /// Those of the commits that Git still has. One that it cleaned up would fail the whole
    /// question for a merge base.
    fn known(&self, points: &[&str]) -> Result<Vec<String>, Error> {
        if points.is_empty() {
            return Ok(Vec::new());
        }
        Ok(points.iter().map(|point| (*point).to_owned()).collect())
    }

    /// The common commits of `head` and the points that are nearest to `head`.
    fn nearest(&self, head: &str, points: &[String]) -> Result<Vec<String>, Error> {
        if points.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["merge-base", "--all", head];
        args.extend(points.iter().map(String::as_str));
        let output = self.git(&args)?;
        if output.exit_code() == Some(1) {
            return Ok(Vec::new());
        }
        commits(&output.checked()?)
    }

    fn count(&self, base: &str, head: &str) -> Result<u64, Error> {
        let range = format!("{base}..{head}");
        let printed = self
            .git(&["rev-list", "--count", &range, "--"])?
            .checked()?;
        String::from_utf8_lossy(&printed)
            .trim_end()
            .parse()
            .map_err(|_| git_failure("Git returned no number of commits"))
    }
}

/// The commits that Git printed, one on each line.
fn commits(printed: &[u8]) -> Result<Vec<String>, Error> {
    printed
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|line| !line.is_empty())
        .map(oid)
        .collect()
}
