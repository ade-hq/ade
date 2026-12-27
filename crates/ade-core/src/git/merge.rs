use std::{ffi::OsString, path::Path, sync::LazyLock};

use regex::Regex;

use super::{GitOutput, GitRunner, ProjectedTree, review::oid, run_git_read, runner::git_failure};
use crate::{wire::common::Error, wire::tasks::TaskTarget};

pub(crate) struct MergeRead<'a> {
    pub(crate) runner: &'a GitRunner,
    pub(crate) path: &'a Path,
}

/// Where a target branch is here: with a remote as last fetched from it.
pub(crate) fn fetched_ref(target: &TaskTarget) -> String {
    match &target.remote {
        Some(remote) => format!("refs/remotes/{remote}/{}", target.branch),
        None => format!("refs/heads/{}", target.branch),
    }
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
        resolve(reference, &|args| self.read(args))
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

    /// Where branches of these names are: with None in this repository, else on that remote, as last
    /// fetched.
    pub(crate) fn branches<'n>(
        &self,
        names: &[&'n str],
    ) -> Result<Vec<(&'n str, Option<String>)>, Error> {
        // Without a pattern Git would list every ref.
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let patterns: Vec<_> = (names.iter())
            .flat_map(|name| {
                [
                    format!("refs/heads/{name}"),
                    format!("refs/remotes/*/{name}"),
                ]
            })
            .collect();
        let mut args = vec!["for-each-ref", "--format=%(refname)"];
        args.extend(patterns.iter().map(String::as_str));
        let listed = self.read(&args)?.checked()?;
        let listed = String::from_utf8_lossy(&listed);
        let place = |reference: &str, name: &str| {
            if reference.strip_prefix("refs/heads/") == Some(name) {
                return Some(None);
            }
            let remote = reference.strip_prefix("refs/remotes/")?;
            let remote = remote.strip_suffix(name)?.strip_suffix('/')?;
            // `origin/release/try` is the branch `release/try` and no `try`.
            (!remote.contains('/')).then(|| Some(remote.to_owned()))
        };
        Ok((listed.lines())
            .flat_map(|reference| {
                (names.iter()).filter_map(move |name| Some((*name, place(reference, name)?)))
            })
            .collect())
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
        let reference = fetched_ref(target);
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
        for commit in self.commits(base, head)? {
            let bytes = self
                .read(&["log", "-1", "--no-walk", "--format=%B", &commit, "--"])?
                .checked()?;
            if String::from_utf8_lossy(&bytes)
                .lines()
                .any(attribution_line)
            {
                return Ok(Some(commit));
            }
        }
        Ok(None)
    }
}

pub(crate) fn resolve(
    reference: &str,
    read: &dyn Fn(&[&str]) -> Result<GitOutput, Error>,
) -> Result<Option<String>, Error> {
    let output = read(&[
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

/// Whether a commit has a workflow file where GitHub looks for them.
pub(crate) fn has_workflow(
    commit: &str,
    read: &dyn Fn(&[&str]) -> Result<GitOutput, Error>,
) -> Result<bool, Error> {
    let listed = read(&[
        "ls-tree",
        "--full-tree",
        "--name-only",
        "-z",
        commit,
        "--",
        ".github/workflows/",
    ])?
    .checked()?;
    Ok(listed
        .split(|&byte| byte == 0)
        .any(|path| path.ends_with(b".yml") || path.ends_with(b".yaml")))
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
