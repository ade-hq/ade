use std::{ffi::OsString, path::Path, sync::LazyLock};

use regex::Regex;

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

    pub(crate) fn attributed_commit(
        &self,
        base: &str,
        head: &str,
    ) -> Result<Option<String>, Error> {
        let commits = self.commits(base, head)?;
        if commits.is_empty() {
            return Ok(None);
        }
        let output = self.read(&["config", "--get-regexp", r"^core\.comment(char|string)$"])?;
        let comment = if output.exit_code() == Some(1) {
            "#".into()
        } else {
            let config = output.checked()?;
            let text = String::from_utf8_lossy(&config);
            let last = |key: &str| {
                text.lines()
                    .filter_map(|line| line.strip_prefix(key))
                    .filter(|value| !value.is_empty())
                    .next_back()
            };
            last("core.commentstring ")
                .or_else(|| last("core.commentchar "))
                .filter(|prefix| *prefix != "auto")
                .unwrap_or("#")
                .to_owned()
        };
        for commit in commits {
            let bytes = self
                .read(&["log", "-1", "--no-walk", "--format=%B", &commit, "--"])?
                .checked()?;
            if String::from_utf8_lossy(&bytes).lines().any(|line| {
                attribution_line(line)
                    || ["#", &comment]
                        .iter()
                        .any(|prefix| line.strip_prefix(*prefix).is_some_and(attribution_line))
            }) {
                return Ok(Some(commit));
            }
        }
        Ok(None)
    }
}

fn attribution_line(line: &str) -> bool {
    static COAUTHOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^co-authored-by\s*:").expect("valid co-author pattern"));
    static GENERATED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:[-*]\s*)?(?:\*\*)?generated\s+(?:with|by)\b")
            .expect("valid generated signature pattern")
    });
    static SIGNOFF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^signed-off-by\s*:\s*").expect("valid sign-off pattern"));
    static EMAIL_DOMAIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@[^>\s]+").expect("valid email domain pattern"));
    static AI_SIGNER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)\b(?:claude|anthropic|codex|openai|copilot|gemini|chatgpt|gpt|",
            r"qwen|alibaba|deepseek|cursor|antigravity|bot)\b"
        ))
        .expect("valid AI signer pattern")
    });
    let line = line.trim_start();
    line.contains('🤖')
        || COAUTHOR.is_match(line)
        || GENERATED.is_match(line)
        || SIGNOFF.find(line).is_some_and(|key| {
            AI_SIGNER.is_match(&EMAIL_DOMAIN.replace_all(&line[key.end()..], ""))
        })
}
