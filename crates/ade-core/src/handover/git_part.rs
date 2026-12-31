use std::{ffi::OsString, fmt::Write, path::Path, time::Instant};

use crate::{
    git::{GitOutput, GitRunner, run_git_read_bounded},
    wire::agents::{
        AdapterHandoverDiffStat, AdapterHandoverOperation, AdapterHandoverUnavailable,
        AdapterHandoverWorktreeDetail,
    },
};

type Failure = AdapterHandoverUnavailable;

#[derive(Clone, Copy)]
pub(crate) struct ReadGit<'a> {
    pub(crate) runner: &'a GitRunner,
    pub(crate) root: &'a Path,
    pub(crate) deadline: Instant,
}

impl ReadGit<'_> {
    pub(super) fn run(&self, args: &[&str]) -> Result<GitOutput, Failure> {
        run_git_read_bounded(
            self.runner,
            self.root,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            self.deadline.saturating_duration_since(Instant::now()),
        )
        .map_err(|error| {
            if error.code == "timeout" {
                Failure::Timeout
            } else {
                Failure::GitFailed
            }
        })
    }

    pub(super) fn required(&self, args: &[&str]) -> Result<Vec<u8>, Failure> {
        let output = self.run(args)?;
        (output.exit_code() == Some(0))
            .then_some(output.stdout)
            .ok_or(Failure::GitFailed)
    }

    fn operation(&self) -> Result<Option<AdapterHandoverOperation>, Failure> {
        let names = [
            "rebase-merge",
            "rebase-apply",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
        ];
        let mut args = vec!["rev-parse", "--path-format=absolute"];
        for name in names {
            args.extend(["--git-path", name]);
        }
        let out = self.required(&args)?;
        let out = std::str::from_utf8(&out).map_err(|_| Failure::GitFailed)?;
        Ok(out
            .lines()
            .zip([
                AdapterHandoverOperation::Rebase,
                AdapterHandoverOperation::Rebase,
                AdapterHandoverOperation::Merge,
                AdapterHandoverOperation::CherryPick,
            ])
            .find_map(|(path, operation)| Path::new(path).exists().then_some(operation)))
    }
}

pub(super) fn worktree(
    git: &ReadGit<'_>,
    default: Option<&str>,
) -> Result<(String, AdapterHandoverWorktreeDetail), Failure> {
    let status = git.required(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--no-renames",
        "--untracked-files=all",
    ])?;
    let mut detail = AdapterHandoverWorktreeDetail {
        branch: None,
        upstream: None,
        ahead: None,
        behind: None,
        default_branch: default.unwrap_or("HEAD").into(),
        ahead_of_default: 0,
        behind_default: 0,
        commits_listed: 0,
        commits_more: 0,
        operation: git.operation()?,
        staged: 0,
        unstaged: 0,
        conflicted: 0,
        untracked: 0,
        diff: AdapterHandoverDiffStat {
            files: 0,
            insertions: 0,
            deletions: 0,
        },
    };
    let mut paths = Vec::new();
    let mut unborn = false;
    for entry in status.split(|byte| *byte == 0) {
        match entry {
            b"# branch.oid (initial)" => unborn = true,
            [b'1', b' ', x, y, ..] => {
                detail.staged += u64::from(*x != b'.');
                detail.unstaged += u64::from(*y != b'.');
            }
            [b'u', b' ', ..] => detail.conflicted += 1,
            [b'?', b' ', path @ ..] => {
                detail.untracked += 1;
                if paths.len() < 200 {
                    paths.push(String::from_utf8_lossy(path));
                }
            }
            _ => {
                let entry = String::from_utf8_lossy(entry);
                if let Some(branch) = entry
                    .strip_prefix("# branch.head ")
                    .filter(|branch| *branch != "(detached)")
                {
                    detail.branch = Some(branch.into());
                } else if let Some(upstream) = entry.strip_prefix("# branch.upstream ") {
                    detail.upstream = Some(upstream.into());
                } else if let Some(counts) = entry
                    .strip_prefix("# branch.ab ")
                    .and_then(|entry| entry.split_once(' '))
                {
                    detail.ahead = counts.0.trim_start_matches('+').parse().ok();
                    detail.behind = counts.1.trim_start_matches('-').parse().ok();
                }
            }
        }
    }
    let mut commits = Vec::new();
    if !unborn && let Some(branch) = default {
        let reference = format!("refs/heads/{branch}");
        let range = format!("{reference}...HEAD");
        let counts = git.required(&["rev-list", "--left-right", "--count", &range, "--"])?;
        let counts = String::from_utf8_lossy(&counts);
        let (behind, ahead) = counts.trim().split_once('\t').ok_or(Failure::GitFailed)?;
        detail.ahead_of_default = ahead.parse().map_err(|_| Failure::GitFailed)?;
        detail.behind_default = behind.parse().map_err(|_| Failure::GitFailed)?;
        if detail.ahead_of_default > 0 {
            commits = git.required(&[
                "log",
                "--max-count=30",
                "--format=%h %s",
                &format!("{reference}..HEAD"),
                "--",
            ])?;
        }
    }
    let commits = String::from_utf8_lossy(&commits);
    detail.commits_listed = commits.lines().count() as u32;
    detail.commits_more = detail
        .ahead_of_default
        .saturating_sub(u64::from(detail.commits_listed));
    let mut diff = Vec::new();
    if !unborn {
        diff = git.required(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--stat=160,110,200",
            "HEAD",
            "--",
        ])?;
    }
    let diff = String::from_utf8_lossy(&diff);
    if let Some(summary) = diff.lines().last() {
        for entry in summary.split(',') {
            let mut words = entry.split_whitespace();
            let Some(count) = words.next().and_then(|word| word.parse().ok()) else {
                continue;
            };
            match words.next() {
                Some("file" | "files") => detail.diff.files = count,
                Some("insertion(+)" | "insertions(+)") => detail.diff.insertions = count,
                Some("deletion(-)" | "deletions(-)") => detail.diff.deletions = count,
                _ => {}
            }
        }
    }
    let mut text = format!(
        "# Worktree\n\nBranch: {}\nUpstream: {} (+{} / -{})\nDefault: {} (+{} / -{})\nOperation: {}\nStaged: {}, unstaged: {}, conflicted: {}, untracked: {}\n",
        detail.branch.as_deref().unwrap_or("detached"),
        detail.upstream.as_deref().unwrap_or("none"),
        detail
            .ahead
            .map_or_else(|| "?".into(), |value| value.to_string()),
        detail
            .behind
            .map_or_else(|| "?".into(), |value| value.to_string()),
        detail.default_branch,
        detail.ahead_of_default,
        detail.behind_default,
        detail
            .operation
            .map_or("none", |operation| match operation {
                AdapterHandoverOperation::Merge => "merge",
                AdapterHandoverOperation::Rebase => "rebase",
                AdapterHandoverOperation::CherryPick => "cherry-pick",
            }),
        detail.staged,
        detail.unstaged,
        detail.conflicted,
        detail.untracked,
    );
    if !commits.is_empty() {
        text.push_str("\n## Commits ahead of default\n\n");
        text.push_str(&commits);
        more(&mut text, detail.commits_more);
    }
    if !diff.is_empty() {
        text.push_str("\n## Diff stat against HEAD\n\n");
        for line in diff.lines() {
            if line.trim() == "..." {
                more(&mut text, detail.diff.files.saturating_sub(200));
            } else {
                let _ = writeln!(text, "{line}");
            }
        }
    }
    if !paths.is_empty() {
        text.push_str("\n## Untracked files\n\n");
        let omitted = detail.untracked.saturating_sub(paths.len() as u64);
        for path in paths {
            let _ = writeln!(text, "- {path:?}");
        }
        more(&mut text, omitted);
    }
    Ok((text, detail))
}

fn more(text: &mut String, count: u64) {
    if count > 0 {
        let _ = writeln!(text, "(and {count} more)");
    }
}
