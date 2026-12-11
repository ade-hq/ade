//! ADE's source repository (1.6): one Git repository in `<data>/source/`, in Rulesync's input
//! layout, one commit per approved revision. A revision is accepted only when none of its items
//! asks for an output S11 does not project; such an item is listed and stays out of the source.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use ade_platform::Paths;
use serde_json::Value;

use super::{
    ProjectionError, Reason, guard::refused_name, jsonc, plan::is_plain_relative, secrets,
};
use crate::git::{GitRunner, sandbox_git};

/// ADE's own `rulesync.jsonc` (1.7 step 1): no orphan sweep, nothing preserved. The scratch
/// directory starts empty, so there is nothing to preserve.
pub const CONFIG: &str = "{\n  \"delete\": false,\n  \"preserveUnmanagedRuleContent\": false,\n  \"preserveUnownedMcpServers\": false,\n  \"preserveUnownedHooks\": false\n}\n";

/// The catalogue servers set to «По проектам»: a file of the source outside `.rulesync/`.
pub const CATALOGUE_MCP: &str = "catalogue/mcp.jsonc";

/// What ADE keeps about each catalogue MCP server beyond its definition (S11-j): a file of the
/// source outside `.rulesync/`, never generated.
pub const CATALOGUE_RECORD: &str = "catalogue/record.json";

pub(super) const TEXT_LIMIT: usize = 1024 * 1024;
pub(super) const SKILL_FILE_LIMIT: usize = 8 * 1024 * 1024;
const IDENTITY: [&str; 4] = [
    "-c",
    "user.name=ADE",
    "-c",
    "user.email=ade@example.invalid",
];

/// The Git operations the source repository needs. The product runs them through the core's
/// `GitRunner` ([`RunnerGit`]); each is one `git` invocation with the owner's configuration
/// switched off.
pub trait SourceGit: Send + Sync {
    fn run(&self, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, ProjectionError>;
}

/// The core's Git runner as the source repository's Git.
pub struct RunnerGit<'a>(pub &'a GitRunner);

impl SourceGit for RunnerGit<'_> {
    fn run(&self, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, ProjectionError> {
        sandbox_git(self.0, cwd, args).map_err(|_| {
            ProjectionError::new(Reason::Source, args.first().copied().unwrap_or("git"))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefusedWhy {
    /// A rule with `claudecode.channel`: `loop.md` or an output style.
    ClaudeChannel,
    /// A rule with `qwencode.channel`: an output style.
    QwenChannel,
    /// A skill with `claudecode.scheduled-task`.
    ScheduledTask,
    /// A `qwencode` block in `mcp.jsonc`.
    QwenMcpBlock,
    /// A tool-scoped server map (`<tool>.mcpServers`) in ADE's own source: its servers are the
    /// shared map's alone (2 + A), so one client cannot get a server the others lack.
    ToolScopedMcp,
    /// An MCP server with a literal value in an env, header or auth field. The value is not kept.
    LiteralSecret {
        server: String,
        field: String,
    },
    /// A name the credential guard refuses.
    Credential(&'static str),
    /// A link inside the owner's tree: listed and skipped, never followed (snapshot, 1.6).
    Link,
    /// A path outside the four trees S11 projects.
    OutsideSource,
    /// Front matter or JSON that does not parse, or text that is not UTF-8.
    Invalid,
    TooLarge,
}

impl RefusedWhy {
    /// The words the owner sees beside the item.
    pub fn describe(&self) -> &'static str {
        match self {
            RefusedWhy::ClaudeChannel
            | RefusedWhy::QwenChannel
            | RefusedWhy::ScheduledTask
            | RefusedWhy::QwenMcpBlock => "not supported in S11",
            RefusedWhy::ToolScopedMcp => "only the shared server map is accepted",
            RefusedWhy::LiteralSecret { .. } => "holds a literal secret",
            RefusedWhy::Credential(_) => "a credential file",
            RefusedWhy::Link => "a link, never followed",
            RefusedWhy::OutsideSource => "not part of the source S11 projects",
            RefusedWhy::Invalid => "cannot be read",
            RefusedWhy::TooLarge => "too large",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedItem {
    /// The item's path below `.rulesync/`, such as `rules/loop.md`.
    pub item: String,
    pub why: RefusedWhy,
}

/// The change of one revision: files to put, relative to the repository root, and paths to
/// remove. Only `.rulesync/rules/*.md`, `.rulesync/skills/<name>/...`, `.rulesync/mcp.jsonc` (or
/// `.json`) and `.rulesync/hooks.jsonc` (or `.json`) are accepted.
#[derive(Debug, Clone, Default)]
pub struct Change {
    pub put: Vec<(String, Vec<u8>)>,
    pub remove: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviseError {
    /// The revision asks for something S11 does not take. Nothing was committed.
    Refused(Vec<RefusedItem>),
    Failed(ProjectionError),
}

impl From<ProjectionError> for ReviseError {
    fn from(error: ProjectionError) -> Self {
        ReviseError::Failed(error)
    }
}

pub(super) fn parse_front_matter(bytes: &[u8]) -> Result<Option<Value>, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Ok(None);
    }
    let mut yaml = String::new();
    for line in lines {
        if matches!(line.trim_end(), "---" | "...") {
            return serde_yaml_ng::from_str::<Value>(&yaml)
                .map(Some)
                .map_err(|_| ());
        }
        yaml.push_str(line);
        yaml.push('\n');
    }
    Err(())
}

fn requested(value: Option<&Value>) -> bool {
    !matches!(value, None | Some(Value::Null) | Some(Value::Bool(false)))
        && value.and_then(Value::as_str) != Some("false")
}

/// The items of one file of a change that S11 does not take. Empty means accepted.
pub fn check_item(rel: &str, bytes: &[u8]) -> Vec<RefusedItem> {
    let refuse = |item: &str, why| {
        vec![RefusedItem {
            item: item.to_owned(),
            why,
        }]
    };
    // «По проектам» servers (2.5): beside `.rulesync/`, outside every input root, never generated.
    if rel == CATALOGUE_MCP {
        return check_mcp(rel, bytes);
    }
    if rel == CATALOGUE_RECORD {
        return super::mcp_record::check_record(rel, bytes);
    }
    let Some(item) = rel
        .strip_prefix(".rulesync/")
        .filter(|_| is_plain_relative(rel))
    else {
        return refuse(rel, RefusedWhy::OutsideSource);
    };
    if let Some(rule) = item.split('/').find_map(refused_name) {
        return refuse(item, RefusedWhy::Credential(rule));
    }
    let segments: Vec<&str> = item.split('/').collect();
    match segments.as_slice() {
        ["rules", name] if name.ends_with(".md") => {
            if bytes.len() > TEXT_LIMIT {
                return refuse(item, RefusedWhy::TooLarge);
            }
            let Ok(front) = parse_front_matter(bytes) else {
                return refuse(item, RefusedWhy::Invalid);
            };
            let front = front.unwrap_or(Value::Null);
            let mut refused = Vec::new();
            if requested(front.pointer("/claudecode/channel")) {
                refused.extend(refuse(item, RefusedWhy::ClaudeChannel));
            }
            if requested(front.pointer("/qwencode/channel")) {
                refused.extend(refuse(item, RefusedWhy::QwenChannel));
            }
            refused
        }
        ["skills", name, ..] if segments.len() >= 3 => {
            if bytes.len() > SKILL_FILE_LIMIT {
                return refuse(item, RefusedWhy::TooLarge);
            }
            if segments.len() == 3 && segments[2] == "SKILL.md" {
                let Ok(front) = parse_front_matter(bytes) else {
                    return refuse(item, RefusedWhy::Invalid);
                };
                if requested(
                    front
                        .as_ref()
                        .and_then(|front| front.pointer("/claudecode/scheduled-task")),
                ) {
                    return refuse(&format!("skills/{name}"), RefusedWhy::ScheduledTask);
                }
            }
            Vec::new()
        }
        ["mcp.jsonc" | "mcp.json"] => check_mcp(item, bytes),
        ["hooks.jsonc" | "hooks.json"] => {
            if bytes.len() > TEXT_LIMIT || jsonc::parse(bytes).is_none() {
                refuse(item, RefusedWhy::Invalid)
            } else {
                Vec::new()
            }
        }
        _ => refuse(item, RefusedWhy::OutsideSource),
    }
}

fn check_mcp(item: &str, bytes: &[u8]) -> Vec<RefusedItem> {
    let refuse = |why| {
        vec![RefusedItem {
            item: item.to_owned(),
            why,
        }]
    };
    if bytes.len() > TEXT_LIMIT {
        return refuse(RefusedWhy::TooLarge);
    }
    let Some(Value::Object(document)) = jsonc::parse(bytes) else {
        return refuse(RefusedWhy::Invalid);
    };
    if document.contains_key("qwencode") {
        return refuse(RefusedWhy::QwenMcpBlock);
    }
    // ADE's own servers are the shared map's; a tool-scoped map is the owner's way to differ.
    if document
        .iter()
        .any(|(key, block)| key != "mcpServers" && block.get("mcpServers").is_some())
    {
        return refuse(RefusedWhy::ToolScopedMcp);
    }
    let mut refused = Vec::new();
    if let Some(servers) = document.get("mcpServers").and_then(Value::as_object) {
        for (name, server) in servers {
            if let Some(field) = server.as_object().and_then(secrets::literal_field) {
                refused.push(RefusedItem {
                    item: item.to_owned(),
                    why: RefusedWhy::LiteralSecret {
                        server: name.clone(),
                        field,
                    },
                });
            }
        }
    }
    refused
}

pub struct SourceRepo<'a> {
    dir: PathBuf,
    git: &'a dyn SourceGit,
}

impl<'a> SourceRepo<'a> {
    /// Opens ADE's source repository at `<data>/source/`, creating it with ADE's `rulesync.jsonc`
    /// as its first revision. A repository without a commit is an initialization that was
    /// interrupted: it is made again from the start. The folder is always ADE's own, never a path
    /// the caller names.
    pub fn open(paths: &dyn Paths, git: &'a dyn SourceGit) -> Result<Self, ProjectionError> {
        let dir = paths.dirs().data.join("source");
        paths
            .ensure_private_dir(&dir)
            .map_err(|_| ProjectionError::new(Reason::Io, "source"))?;
        let repo = SourceRepo { dir, git };
        let git_dir = repo.dir.join(".git");
        // Only a repository that is positively an unborn one (or an empty `.git` that a stopped
        // `git init` left) is made again. A Git that fails to start or times out, or a repository
        // that has refs but a HEAD that does not resolve, is an error: nothing is deleted.
        let make_again = if !git_dir.exists() {
            true
        } else if repo.head().is_ok() {
            false
        } else if std::fs::read_dir(&git_dir).is_ok_and(|mut entries| entries.next().is_none())
            || repo.git(&["for-each-ref", "--count=1"])?.is_empty()
        {
            true
        } else {
            return Err(ProjectionError::new(Reason::Source, "source repository"));
        };
        if make_again {
            if git_dir.exists() {
                std::fs::remove_dir_all(&git_dir)
                    .map_err(|_| ProjectionError::new(Reason::Io, "source"))?;
            }
            repo.git(&["init", "--template=", "-b", "main"])?;
            std::fs::write(repo.dir.join("rulesync.jsonc"), CONFIG)
                .map_err(|_| ProjectionError::new(Reason::Io, "rulesync.jsonc"))?;
            repo.git(&["add", "--", "rulesync.jsonc"])?;
            repo.commit("Initialize the source")?;
        }
        Ok(repo)
    }

    /// Opens the source repository only when it exists and has a revision: nothing is created,
    /// so a launch that only reads the catalogue leaves a machine without one as it is. `None`
    /// when there is no repository yet or its HEAD does not resolve.
    pub fn existing(
        paths: &dyn Paths,
        git: &'a dyn SourceGit,
    ) -> Result<Option<Self>, ProjectionError> {
        let dir = paths.dirs().data.join("source");
        if !dir.join(".git").exists() {
            return Ok(None);
        }
        let repo = SourceRepo { dir, git };
        Ok(repo.head().is_ok().then_some(repo))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// One file of a committed revision, or `None` when the revision does not have it. Reads the
    /// object database, never the working tree, so a revision being written is not seen half done.
    pub fn read_at(&self, revision: &str, rel: &str) -> Result<Option<Vec<u8>>, ProjectionError> {
        if !is_revision(revision) || !is_plain_relative(rel) {
            return Err(ProjectionError::new(Reason::Source, "revision path"));
        }
        let spec = format!("{revision}:{rel}");
        let listed = self.git(&["ls-tree", "--name-only", revision, "--", rel])?;
        if listed.is_empty() {
            return Ok(None);
        }
        let bytes = self.git(&["cat-file", "blob", &spec])?;
        if bytes.len() > TEXT_LIMIT {
            return Err(ProjectionError::new(Reason::Source, rel));
        }
        Ok(Some(bytes))
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>, ProjectionError> {
        self.git.run(&self.dir, args)
    }

    fn commit(&self, message: &str) -> Result<(), ProjectionError> {
        let mut args = IDENTITY.to_vec();
        args.extend(["commit", "-m", message]);
        self.git(&args).map(|_| ())
    }

    /// The commit of the latest revision.
    pub fn head(&self) -> Result<String, ProjectionError> {
        let output = self.git(&["rev-parse", "--verify", "HEAD"])?;
        let revision = String::from_utf8_lossy(&output).trim().to_owned();
        if is_revision(&revision) {
            Ok(revision)
        } else {
            Err(ProjectionError::new(Reason::Source, "rev-parse"))
        }
    }

    /// Back to the last revision: tracked files as committed, nothing untracked.
    fn reset(&self) -> Result<(), ProjectionError> {
        self.git(&["reset", "--hard", "HEAD"])?;
        self.git(&["clean", "-fdq"]).map(|_| ())
    }

    /// Commits one revision. It starts from the last revision with nothing else on disk, checks
    /// every item (one that S11 does not take refuses the whole revision and nothing is written),
    /// applies the change and stages exactly the paths of the change. After any failure the tree
    /// goes back to the last revision, so a retry never commits leftovers.
    pub fn revise(&self, change: &Change) -> Result<String, ReviseError> {
        self.revise_with_modes(change, &BTreeMap::new())
    }

    /// [`SourceRepo::revise`] with the permission bits of some of the files put, by path as in
    /// `change.put`. A file listed there is written with those bits, so Git records its
    /// executable bit and a checkout restores it (the home import, section 5: skill folders are
    /// copied as they are). `Change` itself has no mode field, so existing callers that build it
    /// as a struct literal are unchanged.
    pub fn revise_with_modes(
        &self,
        change: &Change,
        modes: &BTreeMap<String, u32>,
    ) -> Result<String, ReviseError> {
        self.reset()?;
        let mut refused: Vec<RefusedItem> = change
            .put
            .iter()
            .flat_map(|(rel, bytes)| check_item(rel, bytes))
            .collect();
        for rel in &change.remove {
            if !is_source_path(rel) {
                refused.push(RefusedItem {
                    item: rel.clone(),
                    why: RefusedWhy::OutsideSource,
                });
            }
        }
        if !refused.is_empty() {
            return Err(ReviseError::Refused(refused));
        }
        let committed = self
            .apply(change, modes)
            .and_then(|()| self.stage(change))
            .and_then(|()| {
                let status = self.git(&["status", "--porcelain"])?;
                if status.is_empty() {
                    return Ok(());
                }
                self.commit(&change.message)
            });
        if let Err(error) = committed {
            let _ = self.reset();
            return Err(error.into());
        }
        Ok(self.head()?)
    }

    /// Stages the paths of the change and nothing else.
    fn stage(&self, change: &Change) -> Result<(), ProjectionError> {
        for rel in &change.remove {
            // Out of the index only: `apply` has already removed the files, and a path that
            // changed kind (a folder that became a file, or the reverse) would otherwise count
            // as a local modification and stop the revision.
            self.git(&[
                "rm",
                "-r",
                "-q",
                "--cached",
                "--ignore-unmatch",
                "--",
                &format!(":(literal){rel}"),
            ])?;
        }
        for (rel, _) in &change.put {
            self.git(&["add", "--", &format!(":(literal){rel}")])?;
        }
        Ok(())
    }

    fn apply(&self, change: &Change, modes: &BTreeMap<String, u32>) -> Result<(), ProjectionError> {
        for rel in &change.remove {
            let path = self.dir.join(rel);
            self.refuse_links(&path)?;
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
                Ok(_) => std::fs::remove_file(&path),
                Err(_) => Ok(()),
            }
            .map_err(|_| ProjectionError::new(Reason::Io, rel.clone()))?;
        }
        for (rel, bytes) in &change.put {
            let path = self.dir.join(rel);
            self.refuse_links(&path)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|_| ProjectionError::new(Reason::Io, rel.clone()))?;
            }
            std::fs::write(&path, bytes)
                .map_err(|_| ProjectionError::new(Reason::Io, rel.clone()))?;
            if let Some(mode) = modes.get(rel) {
                ade_platform::set_permission_bits(&path, *mode)
                    .map_err(|_| ProjectionError::new(Reason::Io, rel.clone()))?;
            }
        }
        Ok(())
    }

    /// No component below the repository root may be a link.
    fn refuse_links(&self, path: &Path) -> Result<(), ProjectionError> {
        let mut current = self.dir.clone();
        for component in path.strip_prefix(&self.dir).unwrap_or(path).components() {
            current.push(component);
            if std::fs::symlink_metadata(&current).is_ok_and(|meta| meta.is_symlink()) {
                return Err(ProjectionError::new(
                    Reason::Link,
                    current.to_string_lossy().into_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Checks out `revision` into the new directory `dest`, for the scratch run (1.7 step 1).
    pub fn checkout(&self, revision: &str, dest: &Path) -> Result<(), ProjectionError> {
        if !is_revision(revision) {
            return Err(ProjectionError::new(Reason::Source, "revision"));
        }
        let dest = dest
            .to_str()
            .ok_or_else(|| ProjectionError::new(Reason::Source, "checkout path"))?;
        self.git(&["worktree", "add", "--detach", "--", dest, revision])
            .map(|_| ())
    }

    /// Removes a checkout made by [`SourceRepo::checkout`]. A checkout that is already gone is
    /// not a failure; any other failure to remove it is.
    pub fn release(&self, dest: &Path) -> Result<(), ProjectionError> {
        let removed = dest
            .to_str()
            .map(|dest| self.git(&["worktree", "remove", "--force", "--", dest]));
        if !matches!(removed, Some(Ok(_))) {
            match std::fs::remove_dir_all(dest) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    return Err(ProjectionError::new(
                        Reason::Io,
                        dest.to_string_lossy().into_owned(),
                    ));
                }
            }
            self.git(&["worktree", "prune"])?;
        }
        Ok(())
    }
}

/// A full object name: 40 hexadecimal digits, or 64 for SHA-256 repositories.
pub fn is_revision(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether a path to remove is one of the four trees of the source.
fn is_source_path(rel: &str) -> bool {
    if rel == CATALOGUE_MCP || rel == CATALOGUE_RECORD {
        return true;
    }
    let Some(item) = rel
        .strip_prefix(".rulesync/")
        .filter(|_| is_plain_relative(rel))
    else {
        return false;
    };
    let segments: Vec<&str> = item.split('/').collect();
    match segments.as_slice() {
        ["rules", name] => name.ends_with(".md"),
        ["skills", _, ..] => true,
        ["mcp.jsonc" | "mcp.json" | "hooks.jsonc" | "hooks.json"] => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused_for(rel: &str, text: &str) -> Vec<RefusedWhy> {
        check_item(rel, text.as_bytes())
            .into_iter()
            .map(|item| item.why)
            .collect()
    }

    #[test]
    fn a_rule_that_asks_for_a_channel_is_refused_with_its_item_named() {
        let loop_rule = "---\nroot: false\nclaudecode:\n  channel: loop\n---\nbody\n";
        let items = check_item(".rulesync/rules/loop.md", loop_rule.as_bytes());
        assert_eq!(
            items,
            vec![RefusedItem {
                item: "rules/loop.md".into(),
                why: RefusedWhy::ClaudeChannel
            }]
        );
        assert_eq!(
            refused_for(
                ".rulesync/rules/style.md",
                "---\nclaudecode: {channel: output-style, name: Rev}\n---\nb\n"
            ),
            vec![RefusedWhy::ClaudeChannel]
        );
        assert_eq!(
            refused_for(
                ".rulesync/rules/q.md",
                "---\nqwencode:\n  channel: output-style\n---\nb\n"
            ),
            vec![RefusedWhy::QwenChannel]
        );
        assert!(refused_for(".rulesync/rules/plain.md", "---\nroot: false\n---\nb\n").is_empty());
        assert!(refused_for(".rulesync/rules/none.md", "no front matter\n").is_empty());
    }

    #[test]
    fn a_scheduled_task_skill_is_refused_as_a_skill() {
        let skill = "---\nname: n\nclaudecode:\n  scheduled-task: true\n---\nb\n";
        let items = check_item(".rulesync/skills/nightly/SKILL.md", skill.as_bytes());
        assert_eq!(items[0].item, "skills/nightly");
        assert_eq!(items[0].why, RefusedWhy::ScheduledTask);
        assert!(
            refused_for(
                ".rulesync/skills/ok/SKILL.md",
                "---\nname: ok\nclaudecode:\n  scheduled-task: false\n---\nb\n"
            )
            .is_empty()
        );
        assert!(refused_for(".rulesync/skills/ok/helper.sh", "echo\n").is_empty());
    }

    #[test]
    fn mcp_refuses_a_qwencode_block_and_a_literal_secret_by_server() {
        assert_eq!(
            refused_for(
                ".rulesync/mcp.jsonc",
                r#"{"mcpServers": {}, "qwencode": {"excluded": ["x"]}}"#
            ),
            vec![RefusedWhy::QwenMcpBlock]
        );
        let items = check_item(
            ".rulesync/mcp.jsonc",
            br#"{"mcpServers": {"ok": {"env": {"T": "${T}"}}, "bad": {"env": {"T": "sk-1"}}}}"#,
        );
        assert_eq!(
            items.iter().map(|item| &item.why).collect::<Vec<_>>(),
            vec![&RefusedWhy::LiteralSecret {
                server: "bad".into(),
                field: "env.T".into()
            }]
        );
        assert!(
            refused_for(
                ".rulesync/mcp.jsonc",
                r#"{"mcpServers": {"a": {"command": "x"}}}"#
            )
            .is_empty()
        );
        // The credential fields of the pinned Rulesync schema are checked too, and only the
        // field and server are named.
        let items = check_item(
            ".rulesync/mcp.jsonc",
            br#"{"mcpServers": {"c": {"crushOauthClientSecret": "plain"}}}"#,
        );
        assert_eq!(
            items.iter().map(|item| &item.why).collect::<Vec<_>>(),
            vec![&RefusedWhy::LiteralSecret {
                server: "c".into(),
                field: "crushOauthClientSecret".into()
            }]
        );
    }

    #[test]
    fn ades_own_source_takes_only_the_shared_server_map() {
        assert_eq!(
            refused_for(
                ".rulesync/mcp.jsonc",
                r#"{"mcpServers": {}, "codexcli": {"mcpServers": {"a": {"command": "x"}}}}"#
            ),
            vec![RefusedWhy::ToolScopedMcp]
        );
        assert_eq!(
            refused_for(
                "catalogue/mcp.jsonc",
                r#"{"claudecode": {"mcpServers": {"a": {"command": "x"}}}}"#
            ),
            vec![RefusedWhy::ToolScopedMcp]
        );
    }

    #[test]
    fn paths_outside_the_four_trees_and_credential_names_are_refused() {
        assert_eq!(
            refused_for(".rulesync/commands/x.md", "b"),
            vec![RefusedWhy::OutsideSource]
        );
        assert_eq!(
            refused_for("rulesync.jsonc", "{}"),
            vec![RefusedWhy::OutsideSource]
        );
        assert_eq!(
            refused_for(".rulesync/../outside.md", "b"),
            vec![RefusedWhy::OutsideSource]
        );
        assert!(matches!(
            refused_for(".rulesync/skills/s/.env", "A=1").as_slice(),
            [RefusedWhy::Credential(_)]
        ));
        assert!(is_revision(&"a".repeat(40)));
        assert!(!is_revision("--upload-pack=x"));
    }

    #[test]
    fn only_the_four_trees_of_the_source_can_be_changed() {
        for rel in [
            ".rulesync/rules/a.md",
            ".rulesync/skills/demo",
            ".rulesync/skills/demo/SKILL.md",
            ".rulesync/mcp.jsonc",
            ".rulesync/hooks.json",
        ] {
            assert!(is_source_path(rel), "{rel}");
        }
        for rel in [
            "rulesync.jsonc",
            ".git/config",
            ".rulesync/rules/a.txt",
            ".rulesync/rules/sub/a.md",
            ".rulesync/../x",
            "/etc/passwd",
            ".rulesync/other.md",
        ] {
            assert!(!is_source_path(rel), "{rel}");
        }
    }
}
