//! The snapshot of the owner's tree (1.6): when the owner chose the layer or an adoption for a
//! detected Rulesync source, each generation copies his `rules/`, `skills/` and `mcp.jsonc` into
//! `<scratch>/owner-tree/` and gives that folder to Rulesync as the second input root, so his item
//! wins over ADE's item of the same name.
//!
//! Every path and its resolved target pass the credential guard before they are opened. A link
//! inside the tree is listed and skipped, never followed. Folders and files Rulesync does not
//! define (the reference setup's `antigravity/`, `projects/` and `gemini.jsonc`) are not copied,
//! and neither is his `hooks.jsonc` (3.4). Items 1.6 does not accept and MCP servers with a
//! literal secret are left out and listed instead of refusing the revision. Nothing here writes
//! outside `dest`, and nothing of the tree enters the source repository.

use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value};

use super::{
    HomeFs, ProjectionError, Reason,
    fs::EntryKind,
    guard::{Guard, refused_name},
    hashing::{FileDigest, canonical_json, dir_hash, hashed_mode, sha256_hex},
    jsonc, secrets,
    source::{RefusedItem, RefusedWhy, SKILL_FILE_LIMIT, TEXT_LIMIT, check_item},
};

/// The folder of the first snapshot inside the scratch directory; later roots follow as
/// `owner-tree-1`, `owner-tree-2` (see [`folder`]).
pub const FOLDER: &str = "owner-tree";

const DEPTH_LIMIT: usize = 16;

/// The scratch folder of the owner's root number `index` (0 is the first, which wins least).
pub fn folder(index: usize) -> String {
    if index == 0 {
        FOLDER.to_owned()
    } else {
        format!("{FOLDER}-{index}")
    }
}

/// Whether a name at the top of the scratch directory is one of the snapshots, an input of the
/// run and not an output.
pub fn is_folder(name: &str) -> bool {
    name == FOLDER
        || name
            .strip_prefix("owner-tree-")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// What was copied, as a `dir` hash, and what was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The folder given to Rulesync as an input root.
    pub dir: PathBuf,
    /// The `dir` hash of the copy: the part that joins the revision.
    pub hash: String,
    /// Items left out, by name and reason, sorted. Never their content.
    pub left_out: Vec<RefusedItem>,
    /// Every MCP server name of the owner's `mcp.jsonc`, in the shared map and in every
    /// tool-scoped map, including servers left out: ADE's server of the same name is dropped for
    /// every client (2 + A).
    pub protected: BTreeSet<String>,
}

/// The revision of a generation: the source commit, plus the hash of each owner's tree that was
/// read, in the order of his input roots (1.6).
pub fn revision(commit: &str, snapshots: &[Snapshot]) -> String {
    snapshots.iter().fold(commit.to_owned(), |text, snapshot| {
        format!("{text}+{}", snapshot.hash)
    })
}

pub(super) struct Copied {
    pub(super) rel: String,
    pub(super) bytes: Vec<u8>,
    pub(super) mode: u32,
}

/// Copies the owner's tree (his `.rulesync` folder) into `dest`, which must not exist yet.
/// `approved` is the folder the owner approved for this input (from the caller's approval, never
/// from the input itself): the listed path and its resolved destination must both lie under it,
/// so a link retargeted outside it is refused. Every read below is then under the tree's own
/// resolved root.
pub fn take(
    fs: &dyn HomeFs,
    tree: &Path,
    approved: &Path,
    dest: &Path,
) -> Result<Snapshot, ProjectionError> {
    let tree_error = |reason| ProjectionError::new(reason, FOLDER);
    let approved_root = fs
        .canonicalize(approved)
        .map_err(|_| tree_error(Reason::Source))?;
    if !(tree.starts_with(approved) || tree.starts_with(&approved_root)) {
        return Err(tree_error(Reason::Guard));
    }
    Guard::new(fs, &approved_root)
        .admit(tree)
        .map_err(|_| tree_error(Reason::Guard))?;
    let root = fs
        .canonicalize(tree)
        .map_err(|_| tree_error(Reason::Source))?;
    let guard = Guard::new(fs, &root);
    if fs
        .metadata(&root)
        .map_err(|_| tree_error(Reason::Source))?
        .kind
        != EntryKind::Dir
    {
        return Err(tree_error(Reason::Source));
    }

    let mut files = Vec::new();
    let mut left_out = Vec::new();
    let mut protected = BTreeSet::new();
    undefined(fs, &root, &mut left_out);
    rules(&guard, fs, &root, &mut files, &mut left_out);
    skills(&guard, fs, &root, &mut files, &mut left_out);
    mcp(&guard, fs, &root, &mut files, &mut left_out, &mut protected);

    std::fs::create_dir(dest).map_err(|_| ProjectionError::new(Reason::Io, FOLDER))?;
    let mut digests = Vec::new();
    for file in &files {
        let path = dest.join(&file.rel);
        write(&path, file).map_err(|_| ProjectionError::new(Reason::Io, file.rel.clone()))?;
        digests.push(FileDigest {
            path: file.rel.clone(),
            mode: hashed_mode(file.mode),
            sha256: sha256_hex(&file.bytes),
        });
    }
    // The names of the servers that hide ADE's servers decide what the run outputs, so they join
    // the hash (names only; a left-out server's values are never kept).
    for name in &protected {
        digests.push(FileDigest {
            path: format!("protected-mcp/{name}"),
            mode: 0,
            sha256: sha256_hex(name.as_bytes()),
        });
    }
    left_out.sort_by(|a, b| a.item.cmp(&b.item));
    Ok(Snapshot {
        dir: dest.to_owned(),
        hash: dir_hash(&digests),
        left_out,
        protected,
    })
}

/// The rules and skills of the folder `root` (canonical) with the checks of a snapshot, and what was
/// left out. Nothing is written: a person's own copy ([`super::approved`]) is made from these bytes.
pub(super) fn rules_and_skills(fs: &dyn HomeFs, root: &Path) -> (Vec<Copied>, Vec<RefusedItem>) {
    let guard = Guard::new(fs, root);
    let mut files = Vec::new();
    let mut left_out = Vec::new();
    undefined(fs, root, &mut left_out);
    rules(&guard, fs, root, &mut files, &mut left_out);
    skills(&guard, fs, root, &mut files, &mut left_out);
    (files, left_out)
}

/// The top-level entries of his tree that are not copied: folders and files Rulesync does not
/// define here (the reference setup's `antigravity/`, `projects/` and `gemini.jsonc`) are listed
/// by name, and never opened. His `hooks.jsonc` is left alone without a listing (3.4).
fn undefined(fs: &dyn HomeFs, root: &Path, left_out: &mut Vec<RefusedItem>) {
    let Ok(entries) = fs.read_dir(root) else {
        return left(left_out, "", RefusedWhy::Invalid);
    };
    for entry in entries {
        let name = entry.text();
        if matches!(
            name.as_str(),
            "rules" | "skills" | "mcp.jsonc" | "hooks.jsonc"
        ) {
            continue;
        }
        let why = match refused_name(&name) {
            Some(rule) => RefusedWhy::Credential(rule),
            None => RefusedWhy::OutsideSource,
        };
        left(left_out, name, why);
    }
}

pub(super) fn write(path: &Path, file: &Copied) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, &file.bytes)?;
    ade_platform::set_permission_bits(path, file.mode)
}

pub(super) fn left(left_out: &mut Vec<RefusedItem>, item: impl Into<String>, why: RefusedWhy) {
    left_out.push(RefusedItem {
        item: item.into(),
        why,
    });
}

/// The kind of `path` if it exists, reading nothing of it.
fn kind(fs: &dyn HomeFs, path: &Path) -> Option<EntryKind> {
    fs.metadata(path).ok().map(|meta| meta.kind)
}

/// Reads one file after the guard has admitted it, from the path the guard resolved. `item`
/// names it if it is left out.
fn read_file(
    guard: &Guard<'_>,
    fs: &dyn HomeFs,
    path: &Path,
    item: &str,
    limit: usize,
    left_out: &mut Vec<RefusedItem>,
) -> Option<(Vec<u8>, u32)> {
    let resolved = match guard.admit(path) {
        Ok(resolved) => resolved,
        Err(rule) => {
            left(left_out, item, RefusedWhy::Credential(rule));
            return None;
        }
    };
    let mode = fs.metadata(path).map(|meta| meta.mode).unwrap_or(0);
    match fs.read(&resolved, limit as u64) {
        Ok(bytes) => Some((bytes, mode)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            left(left_out, item, RefusedWhy::TooLarge);
            None
        }
        Err(_) => {
            left(left_out, item, RefusedWhy::Invalid);
            None
        }
    }
}

/// `rules/*.md`. Anything else in the folder is something Rulesync does not define.
fn rules(
    guard: &Guard<'_>,
    fs: &dyn HomeFs,
    root: &Path,
    files: &mut Vec<Copied>,
    left_out: &mut Vec<RefusedItem>,
) {
    let dir = root.join("rules");
    match kind(fs, &dir) {
        Some(EntryKind::Dir) => {}
        Some(EntryKind::Link) => return left(left_out, "rules", RefusedWhy::Link),
        _ => return,
    }
    let Ok(entries) = fs.read_dir(&dir) else {
        return left(left_out, "rules", RefusedWhy::Invalid);
    };
    for entry in entries {
        let name = entry.text();
        let item = format!("rules/{name}");
        if let Some(rule) = refused_name(&name) {
            left(left_out, item, RefusedWhy::Credential(rule));
            continue;
        }
        match entry.kind {
            EntryKind::Link => left(left_out, item, RefusedWhy::Link),
            EntryKind::File if name.ends_with(".md") => {
                let Some((bytes, mode)) = read_file(
                    guard,
                    fs,
                    &dir.join(&entry.name),
                    &item,
                    TEXT_LIMIT,
                    left_out,
                ) else {
                    continue;
                };
                let refused = check_item(&format!(".rulesync/{item}"), &bytes);
                if refused.is_empty() {
                    files.push(Copied {
                        rel: item,
                        bytes,
                        mode,
                    });
                } else {
                    left_out.extend(refused);
                }
            }
            _ => {}
        }
    }
}

/// `skills/<name>/...`: every regular file of a skill folder. A skill that holds a credential
/// name anywhere inside is omitted whole and listed by name, and none of its files is opened. A
/// link inside it is listed and skipped, never followed (5.3). A skill whose `SKILL.md` 1.6 does
/// not accept is omitted too.
fn skills(
    guard: &Guard<'_>,
    fs: &dyn HomeFs,
    root: &Path,
    files: &mut Vec<Copied>,
    left_out: &mut Vec<RefusedItem>,
) {
    let dir = root.join("skills");
    match kind(fs, &dir) {
        Some(EntryKind::Dir) => {}
        Some(EntryKind::Link) => return left(left_out, "skills", RefusedWhy::Link),
        _ => return,
    }
    let Ok(entries) = fs.read_dir(&dir) else {
        return left(left_out, "skills", RefusedWhy::Invalid);
    };
    for entry in entries {
        let name = entry.text();
        let item = format!("skills/{name}");
        if let Some(rule) = refused_name(&name) {
            left(left_out, item, RefusedWhy::Credential(rule));
            continue;
        }
        match entry.kind {
            EntryKind::Link => left(left_out, item, RefusedWhy::Link),
            EntryKind::Dir => {
                let path = dir.join(&entry.name);
                if let Some((_, rule)) = credential_inside(fs, &path, 0) {
                    left(left_out, item, RefusedWhy::Credential(rule));
                    continue;
                }
                let mut copied = Vec::new();
                let mut skipped = Vec::new();
                skill_folder(
                    guard,
                    fs,
                    &path,
                    &item,
                    0,
                    SKILL_FILE_LIMIT,
                    &mut copied,
                    &mut skipped,
                );
                let whole = copied
                    .iter()
                    .find(|file| file.rel == format!("{item}/SKILL.md"))
                    .map(|file| check_item(&format!(".rulesync/{}", file.rel), &file.bytes))
                    .unwrap_or_default();
                if whole.is_empty() {
                    files.extend(copied);
                    left_out.extend(skipped);
                } else {
                    left_out.extend(whole);
                }
            }
            _ => {}
        }
    }
}

/// The first credential name below `dir`, as its path there, and its rule. Found by names alone:
/// nothing is opened.
pub(super) fn credential_inside(
    fs: &dyn HomeFs,
    dir: &Path,
    depth: usize,
) -> Option<(String, &'static str)> {
    let entries = fs.read_dir(dir).ok()?;
    for entry in entries {
        let name = entry.text();
        if let Some(rule) = refused_name(&name) {
            return Some((name, rule));
        }
        if entry.kind == EntryKind::Dir
            && depth < DEPTH_LIMIT
            && let Some((inner, rule)) = credential_inside(fs, &dir.join(&entry.name), depth + 1)
        {
            return Some((format!("{name}/{inner}"), rule));
        }
    }
    None
}

/// The regular files of one skill folder, each read once and at most `limit` bytes. The snapshot
/// reads at most `SKILL_FILE_LIMIT`; the home import (5) reads at most 1 MiB.
#[allow(clippy::too_many_arguments)]
pub(super) fn skill_folder(
    guard: &Guard<'_>,
    fs: &dyn HomeFs,
    dir: &Path,
    prefix: &str,
    depth: usize,
    limit: usize,
    copied: &mut Vec<Copied>,
    skipped: &mut Vec<RefusedItem>,
) {
    let Ok(entries) = fs.read_dir(dir) else {
        return left(skipped, prefix, RefusedWhy::Invalid);
    };
    for entry in entries {
        let name = entry.text();
        let item = format!("{prefix}/{name}");
        let path = dir.join(&entry.name);
        match entry.kind {
            EntryKind::Link => left(skipped, item, RefusedWhy::Link),
            EntryKind::Other => left(skipped, item, RefusedWhy::Invalid),
            EntryKind::Dir if depth >= DEPTH_LIMIT => left(skipped, item, RefusedWhy::TooLarge),
            EntryKind::Dir => {
                if let Err(rule) = guard.admit(&path) {
                    left(skipped, item, RefusedWhy::Credential(rule));
                } else {
                    skill_folder(guard, fs, &path, &item, depth + 1, limit, copied, skipped);
                }
            }
            EntryKind::File => {
                if let Some((bytes, mode)) = read_file(guard, fs, &path, &item, limit, skipped) {
                    copied.push(Copied {
                        rel: item,
                        bytes,
                        mode,
                    });
                }
            }
        }
    }
}

/// `mcp.jsonc` whole, minus each server that holds a literal value in `env`, `headers` or an
/// auth field, and minus a `qwencode` block (1.6). A `${VAR}` reference stays a reference. The
/// copy is written as plain JSON, which Rulesync reads as JSONC. Every server name, left out or
/// not, in the shared map or a tool-scoped one, is recorded as protected.
fn mcp(
    guard: &Guard<'_>,
    fs: &dyn HomeFs,
    root: &Path,
    files: &mut Vec<Copied>,
    left_out: &mut Vec<RefusedItem>,
    protected: &mut BTreeSet<String>,
) {
    const ITEM: &str = "mcp.jsonc";
    let path = root.join(ITEM);
    match kind(fs, &path) {
        Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return left(left_out, ITEM, RefusedWhy::Link),
        _ => return,
    }
    let Some((bytes, mode)) = read_file(guard, fs, &path, ITEM, TEXT_LIMIT, left_out) else {
        return;
    };
    let Some(Value::Object(mut document)) = jsonc::parse(&bytes) else {
        return left(left_out, ITEM, RefusedWhy::Invalid);
    };
    if document.remove("qwencode").is_some() {
        left(left_out, ITEM, RefusedWhy::QwenMcpBlock);
    }
    // The shared map and every tool-scoped `<tool>.mcpServers` block, as `check_item` reads them.
    let mut blocks: Vec<&mut Map<String, Value>> = Vec::new();
    for (key, value) in document.iter_mut() {
        if key == "mcpServers" {
            if let Value::Object(servers) = value {
                blocks.push(servers);
            }
        } else if let Some(Value::Object(servers)) = value.get_mut("mcpServers") {
            blocks.push(servers);
        }
    }
    for servers in blocks {
        protected.extend(servers.keys().cloned());
        let literal: Vec<(String, String)> = servers
            .iter()
            .filter_map(|(name, server)| {
                server
                    .as_object()
                    .and_then(secrets::literal_field)
                    .map(|field| (name.clone(), field))
            })
            .collect();
        for (server, field) in literal {
            servers.remove(&server);
            left(left_out, ITEM, RefusedWhy::LiteralSecret { server, field });
        }
    }
    files.push(Copied {
        rel: ITEM.to_owned(),
        bytes: canonical_json(&Value::Object(document)).into_bytes(),
        mode,
    });
}
