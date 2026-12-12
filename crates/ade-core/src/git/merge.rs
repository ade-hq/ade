use std::{ffi::OsString, path::Path};

use super::{GitOutput, GitRunner, ProjectedTree, review::oid, run_git_read, runner::git_failure};
use crate::{wire::common::Error, wire::tasks::TaskTarget};

pub(crate) struct MergeRead<'a> {
    pub(crate) runner: &'a GitRunner,
    pub(crate) path: &'a Path,
}

impl MergeRead<'_> {
    fn read(&self, args: &[&str]) -> Result<GitOutput, Error> {
        run_git_read(
            self.runner,
            self.path,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
        )
    }

    pub(crate) fn resolve(&self, reference: &str) -> Result<Option<String>, Error> {
        let output = self.read(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ])?;
        if output.exit_code() == Some(1) {
            return Ok(None);
        }
        oid(&output.checked()?).map(Some)
    }

    pub(crate) fn target(&self, target: &TaskTarget) -> Result<Option<String>, Error> {
        let reference = format!("refs/heads/{}", target.branch);
        let Some(remote) = &target.remote else {
            return self.resolve(&reference);
        };
        let bytes = self
            .read(&[
                "-c",
                "protocol.ext.allow=never",
                "ls-remote",
                "--refs",
                "--",
                remote,
                &reference,
            ])?
            .checked()?;
        for line in bytes.split(|&byte| byte == b'\n') {
            if let Some((sha, name)) = line
                .iter()
                .position(|&byte| byte == b'\t')
                .map(|tab| (&line[..tab], &line[tab + 1..]))
                && name.strip_suffix(b"\r").unwrap_or(name) == reference.as_bytes()
            {
                return oid(sha).map(Some);
            }
        }
        Ok(None)
    }

    pub(crate) fn is_ancestor(&self, base: &str, head: &str) -> Result<bool, Error> {
        let output = self.read(&["merge-base", "--is-ancestor", base, head])?;
        if output.exit_code() == Some(1) {
            return Ok(false);
        }
        output.checked().map(|_| true)
    }

    pub(crate) fn base(&self, first: &str, second: &str) -> Result<Option<String>, Error> {
        let output = self.read(&["merge-base", first, second])?;
        if output.exit_code() == Some(1) {
            return Ok(None);
        }
        oid(&output.checked()?).map(Some)
    }

    pub(crate) fn parents(&self, commit: &str) -> Result<Vec<String>, Error> {
        let output = self
            .read(&["show", "-s", "--format=%P", commit, "--"])?
            .checked()?;
        output
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .map(oid)
            .collect()
    }

    pub(crate) fn previous_target(
        &self,
        target: &TaskTarget,
        commit: &str,
    ) -> Result<Option<String>, Error> {
        let reference = match &target.remote {
            Some(remote) => format!("refs/remotes/{remote}/{}", target.branch),
            None => format!("refs/heads/{}", target.branch),
        };
        let exists = self.read(&["reflog", "exists", &reference])?;
        if exists.exit_code() == Some(1) {
            return Ok(None);
        }
        exists.checked()?;
        let bytes = self
            .read(&["reflog", "show", "--format=%H", "-100", &reference, "--"])?
            .checked()?;
        bytes
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .skip_while(|part| *part != commit.as_bytes())
            .nth(1)
            .map(oid)
            .transpose()
    }

    pub(crate) fn tree(&self, commit: &str) -> Result<String, Error> {
        super::commit_tree(self.runner, self.path, commit)
    }

    pub(crate) fn merge_tree(&self, first: &str, second: &str) -> Result<ProjectedTree, Error> {
        let output = self.read(&["merge-tree", "--write-tree", first, second])?;
        match output.exit_code() {
            Some(0) => oid(&output.stdout).map(ProjectedTree::Clean),
            Some(1) => Ok(ProjectedTree::Conflict),
            Some(129) => Ok(ProjectedTree::Unsupported),
            _ => Err(git_failure("Git could not compute the merge tree")),
        }
    }

    pub(crate) fn commits(&self, base: &str, head: &str) -> Result<Vec<String>, Error> {
        let range = format!("{base}..{head}");
        let output = self
            .read(&["rev-list", "--reverse", "--topo-order", &range, "--"])?
            .checked()?;
        output
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .map(oid)
            .collect()
    }

    pub(crate) fn attribution(&self, commit: &str) -> Result<bool, Error> {
        let bytes = self
            .read(&[
                "log",
                "-1",
                "--no-walk",
                "--format=%B%x00%(trailers:only)",
                commit,
                "--",
            ])?
            .checked()?;
        let text = String::from_utf8_lossy(&bytes);
        let (message, trailers) = text
            .split_once('\0')
            .ok_or_else(|| git_failure("Git returned an invalid commit message"))?;
        Ok(message.contains('🤖')
            || message.lines().map(str::trim_start).any(|line| {
                let line = line.to_ascii_lowercase();
                line.starts_with("generated with ")
                    || line.starts_with("generated by ")
                    || matches!(line.as_str(), "generated with" | "generated by")
            })
            || trailers.lines().any(|line| {
                let line = line.to_ascii_lowercase();
                line.starts_with("co-authored-by:")
                    || line
                        .strip_prefix("signed-off-by:")
                        .is_some_and(|signature| {
                            [
                                "claude",
                                "anthropic",
                                "codex",
                                "openai",
                                "copilot",
                                "gemini",
                                "chatgpt",
                                "qwen",
                                "deepseek",
                                "cursor",
                                "antigravity",
                            ]
                            .iter()
                            .any(|tool| {
                                signature
                                    .split(|c: char| !c.is_ascii_alphanumeric())
                                    .any(|word| word == *tool)
                            })
                        })
            }))
    }
}
