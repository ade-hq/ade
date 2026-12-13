//! Clone input and on-disk evidence (projects.md 7.2).

use std::fs;
use std::path::Path;

use url::Url;

use crate::git::{GitOutput, GitRunner, read_isolated};

pub(super) fn valid(remote: &str) -> bool {
    if remote
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '?' | '#' | '\\'))
    {
        return false;
    }
    if let Some((scheme, rest)) = remote.split_once("://") {
        let Some((authority, path)) = rest.split_once('/') else {
            return false;
        };
        if authority.is_empty() || path.is_empty() {
            return false;
        }
        let user_ok = match scheme {
            "https" => !authority.contains('@'),
            "ssh" => authority
                .split_once('@')
                .is_none_or(|(login, host)| valid_login(login) && !host.contains('@')),
            _ => false,
        };
        return user_ok && Url::parse(remote).is_ok_and(|url| url.has_host());
    }
    let Some((login, location)) = remote.split_once('@') else {
        return false;
    };
    let split = if location.starts_with('[') {
        location
            .split_once("]:")
            .map(|(host, path)| (&location[..host.len() + 1], path))
    } else {
        location.split_once(':')
    };
    split.is_some_and(|(host, path)| {
        valid_login(login)
            && !host.starts_with('-')
            && !path.is_empty()
            && url::Host::parse(host).is_ok()
    })
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && !login.starts_with('-')
        && login
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'+'))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Evidence {
    Empty,
    Partial,
    Complete,
}

/// A successful clone is reusable even if the core crashed before it journaled the exit. A
/// partial clone is safe to retry only when all its files are inside a real `.git` directory.
pub(super) fn inspect(
    runner: &GitRunner,
    target: &Path,
    remote: &str,
    recorded: bool,
) -> Option<Evidence> {
    let mut entries = fs::read_dir(target).ok()?;
    let Some(first) = entries.next() else {
        return Some(Evidence::Empty);
    };
    let only_git = first.ok()?.file_name() == ".git" && entries.next().is_none();
    let dot_git = target.join(".git");
    if !fs::symlink_metadata(&dot_git).ok()?.is_dir() {
        return None;
    }
    let probe = |args: &[&str]| read_isolated(runner, target, args).ok();
    let git_dir = probe(&["rev-parse", "--absolute-git-dir"])?;
    if git_dir.exit_code() == Some(128) {
        return (only_git && !recorded).then_some(Evidence::Partial);
    }
    let actual = fs::canonicalize(line(&git_dir)?).ok()?;
    if actual != fs::canonicalize(dot_git).ok()? {
        return None;
    }
    let origin = probe(&["config", "--local", "--get-all", "remote.origin.url"])?;
    if line(&origin)? != remote {
        return None;
    }
    if recorded {
        return Some(Evidence::Complete);
    }
    let head = probe(&["rev-parse", "--verify", "--quiet", "HEAD"])?;
    if head.exit_code() == Some(1) {
        return only_git.then_some(Evidence::Partial);
    }
    line(&head)?;
    let upstream = probe(&["rev-parse", "--verify", "--quiet", "@{upstream}"])?;
    // A detached clone may not have an upstream, so require a clean checkout and a usable HEAD.
    if let Some(upstream) = line(&upstream)
        && line(&head)? != upstream
    {
        return None;
    }
    let status = probe(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignored",
    ])?;
    (status.exit_code() == Some(0) && status.stdout.is_empty()).then_some(Evidence::Complete)
}

fn line(output: &GitOutput) -> Option<&str> {
    if output.exit_code() != Some(0) {
        return None;
    }
    std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|s| s.strip_suffix('\n'))
        .map(|s| s.trim_end_matches('\r'))
}
