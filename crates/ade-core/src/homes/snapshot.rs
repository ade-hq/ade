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

/// The folder of the snapshot inside the scratch directory.
pub const FOLDER: &str = "owner-tree";

const DEPTH_LIMIT: usize = 16;

/// What was copied, as a `dir` hash, and what was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The folder given to Rulesync as its second input root.
    pub dir: PathBuf,
    /// The `dir` hash of the copy: the part that joins the revision.
    pub hash: String,
    /// Items left out, by name and reason, sorted. Never their content.
    pub left_out: Vec<RefusedItem>,
}

/// The revision of a generation: the source commit, plus the snapshot's hash when an owner's
/// tree was read (1.6).
pub fn revision(commit: &str, snapshot: Option<&Snapshot>) -> String {
    match snapshot {
        Some(snapshot) => format!("{commit}+{}", snapshot.hash),
        None => commit.to_owned(),
    }
}

struct Copied {
    rel: String,
    bytes: Vec<u8>,
    mode: u32,
}

/// Copies the owner's tree (his `.rulesync` folder) into `dest`, which must not exist yet.
pub fn take(fs: &dyn HomeFs, tree: &Path, dest: &Path) -> Result<Snapshot, ProjectionError> {
    let guard = Guard::new(fs);
    let tree_error = |reason| ProjectionError::new(reason, FOLDER);
    guard.admit(tree).map_err(|_| tree_error(Reason::Guard))?;
    let root = fs
        .canonicalize(tree)
        .map_err(|_| tree_error(Reason::Source))?;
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
    rules(fs, &root, &mut files, &mut left_out);
    skills(fs, &root, &mut files, &mut left_out);
    mcp(fs, &root, &mut files, &mut left_out);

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
    left_out.sort_by(|a, b| a.item.cmp(&b.item));
    Ok(Snapshot {
        dir: dest.to_owned(),
        hash: dir_hash(&digests),
        left_out,
    })
}

fn write(path: &Path, file: &Copied) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, &file.bytes)?;
    ade_platform::set_permission_bits(path, file.mode)
}

fn left(left_out: &mut Vec<RefusedItem>, item: impl Into<String>, why: RefusedWhy) {
    left_out.push(RefusedItem {
        item: item.into(),
        why,
    });
}

/// The kind of `path` if it exists, reading nothing of it.
fn kind(fs: &dyn HomeFs, path: &Path) -> Option<EntryKind> {
    fs.metadata(path).ok().map(|meta| meta.kind)
}

/// Reads one file after the guard has admitted it. `item` names it if it is left out.
fn read_file(
    fs: &dyn HomeFs,
    path: &Path,
    item: &str,
    limit: usize,
    left_out: &mut Vec<RefusedItem>,
) -> Option<(Vec<u8>, u32)> {
    if let Err(rule) = Guard::new(fs).admit(path) {
        left(left_out, item, RefusedWhy::Credential(rule));
        return None;
    }
    let mode = fs.metadata(path).map(|meta| meta.mode).unwrap_or(0);
    match fs.read(path, limit as u64) {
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
fn rules(fs: &dyn HomeFs, root: &Path, files: &mut Vec<Copied>, left_out: &mut Vec<RefusedItem>) {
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
                let Some((bytes, mode)) =
                    read_file(fs, &dir.join(&entry.name), &item, TEXT_LIMIT, left_out)
                else {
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

/// `skills/<name>/...`: every regular file of a skill folder, below the per-path check. A path
/// the check refuses or a link is listed and skipped; a skill whose `SKILL.md` 1.6 does not
/// accept is left out whole.
fn skills(fs: &dyn HomeFs, root: &Path, files: &mut Vec<Copied>, left_out: &mut Vec<RefusedItem>) {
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
                let mut copied = Vec::new();
                let mut skipped = Vec::new();
                skill_folder(
                    fs,
                    &dir.join(&entry.name),
                    &item,
                    0,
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

fn skill_folder(
    fs: &dyn HomeFs,
    dir: &Path,
    prefix: &str,
    depth: usize,
    copied: &mut Vec<Copied>,
    skipped: &mut Vec<RefusedItem>,
) {
    let Ok(entries) = fs.read_dir(dir) else {
        return left(skipped, prefix, RefusedWhy::Invalid);
    };
    for entry in entries {
        let name = entry.text();
        let item = format!("{prefix}/{name}");
        if let Some(rule) = refused_name(&name) {
            left(skipped, item, RefusedWhy::Credential(rule));
            continue;
        }
        let path = dir.join(&entry.name);
        match entry.kind {
            EntryKind::Link => left(skipped, item, RefusedWhy::Link),
            EntryKind::Other => left(skipped, item, RefusedWhy::Invalid),
            EntryKind::Dir if depth >= DEPTH_LIMIT => left(skipped, item, RefusedWhy::TooLarge),
            EntryKind::Dir => {
                if let Err(rule) = Guard::new(fs).admit(&path) {
                    left(skipped, item, RefusedWhy::Credential(rule));
                } else {
                    skill_folder(fs, &path, &item, depth + 1, copied, skipped);
                }
            }
            EntryKind::File => {
                if let Some((bytes, mode)) = read_file(fs, &path, &item, SKILL_FILE_LIMIT, skipped)
                {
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
/// copy is written as plain JSON, which Rulesync reads as JSONC.
fn mcp(fs: &dyn HomeFs, root: &Path, files: &mut Vec<Copied>, left_out: &mut Vec<RefusedItem>) {
    const ITEM: &str = "mcp.jsonc";
    let path = root.join(ITEM);
    match kind(fs, &path) {
        Some(EntryKind::File) => {}
        Some(EntryKind::Link) => return left(left_out, ITEM, RefusedWhy::Link),
        _ => return,
    }
    let Some((bytes, mode)) = read_file(fs, &path, ITEM, TEXT_LIMIT, left_out) else {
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
