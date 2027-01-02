//! The layer folder (1.5, "The layer" and "Updates"): the `rules/` and `skills/` of the active
//! source revision that the catalogue has on, built beside the live folder and exchanged with it
//! in one step, so his Rulesync never finds the first input root missing and never reads a half
//! built tree for longer than one run.
//!
//! The layer carries non-root rules and skills only, and never `mcp.jsonc`, hooks, ignore,
//! permissions, commands or subagents. Every rule starts its body with the marker line of
//! [`marker`](super::marker). Everything is read from a checkout of the revision through the
//! credential guard, and written below ADE's own data folder.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use ade_platform::Paths;
use serde_json::Value;

use super::{LayerItems, LayerPaths, marker};
use crate::homes::{
    ProjectionError, Reason,
    fs::{EntryKind, HomeFs},
    guard::{Guard, refused_name},
    hashing::{FileDigest, dir_hash, hashed_mode, sha256_hex},
    source::{
        RefusedItem, RefusedWhy, SKILL_FILE_LIMIT, SourceRepo, TEXT_LIMIT, parse_front_matter,
    },
};

const DEPTH_LIMIT: usize = 16;

/// One build or exchange at a time: the folder `next` is made by exactly one run.
static LAYER_LOCK: Mutex<()> = Mutex::new(());

/// Which catalogue items are on. The catalogue record is S11-j's; until it exists the caller can
/// pass `All`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    All,
    Only(LayerItems),
}

impl Selection {
    fn takes_rule(&self, name: &str) -> bool {
        match self {
            Selection::All => true,
            Selection::Only(items) => items.rules.contains(name),
        }
    }

    fn takes_skill(&self, name: &str) -> bool {
        match self {
            Selection::All => true,
            Selection::Only(items) => items.skills.contains(name),
        }
    }
}

/// A finished build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub revision: String,
    /// The `dir` hash of the layer tree (1.6).
    pub hash: String,
    pub items: LayerItems,
    /// Items the previous layer held that this one does not: their generated copies in his homes
    /// may remain (1.5, "Removed items may remain").
    pub removed: LayerItems,
    /// Root rules, which stay out of the layer, by name.
    pub root_rules: Vec<String>,
    /// Items the layer could not carry, by name and reason. Never their content.
    pub left_out: Vec<RefusedItem>,
    /// Leftovers of the exchange that could not be removed. They hold nothing his Rulesync reads.
    pub cleanup_failures: Vec<String>,
}

struct OutFile {
    rel: String,
    bytes: Vec<u8>,
    mode: u32,
}

/// What ADE needs to build a layer.
pub struct LayerBuilder<'a> {
    pub paths: &'a dyn Paths,
    pub fs: &'a dyn HomeFs,
    pub source: &'a SourceRepo<'a>,
}

impl LayerBuilder<'_> {
    /// Builds the layer of `revision` and swaps it in. The old layer stays live until the swap;
    /// after any failure it is untouched.
    pub fn build(&self, revision: &str, selection: &Selection) -> Result<Built, ProjectionError> {
        let layer = LayerPaths::new(self.paths);
        let _running = LAYER_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let before = list_items(self.fs, &layer.layer);
        self.paths
            .ensure_private_dir(&layer.scratch)
            .map_err(|_| ProjectionError::new(Reason::Io, "layer-scratch"))?;
        let checkout = layer.scratch.join("source");
        // A checkout left by a run that was cut off is ADE's own scratch: it goes first.
        self.source.release(&checkout)?;
        let made = self
            .source
            .checkout(revision, &checkout)
            .and_then(|()| self.collect(&checkout, revision, selection))
            .and_then(|collected| {
                let failures = publish(&layer, &collected.files)?;
                Ok((collected, failures))
            });
        let mut failures = Vec::new();
        if let Err(error) = self.source.release(&checkout) {
            failures.push(format!("checkout {}", error.item.unwrap_or_default()));
        }
        match made {
            Ok((collected, exchange_failures)) => {
                failures.extend(exchange_failures);
                Ok(Built {
                    revision: revision.to_owned(),
                    hash: collected.hash,
                    removed: before.minus(&collected.items),
                    items: collected.items,
                    root_rules: collected.root_rules,
                    left_out: collected.left_out,
                    cleanup_failures: failures,
                })
            }
            Err(error) => {
                let _ = remove_tree(&layer.next);
                Err(error.with_cleanup(&failures))
            }
        }
    }

    fn collect(
        &self,
        checkout: &Path,
        revision: &str,
        selection: &Selection,
    ) -> Result<Collected, ProjectionError> {
        let root = self
            .fs
            .canonicalize(checkout)
            .map_err(|_| ProjectionError::new(Reason::Source, "checkout"))?;
        let guard = Guard::new(self.fs, &root);
        let input = root.join(".rulesync");
        let mut collected = Collected::default();
        self.rules(&guard, &input, revision, selection, &mut collected);
        self.skills(&guard, &input, selection, &mut collected);
        let digests: Vec<FileDigest> = collected
            .files
            .iter()
            .map(|file| FileDigest {
                path: file.rel.clone(),
                mode: hashed_mode(file.mode),
                sha256: sha256_hex(&file.bytes),
            })
            .collect();
        collected.hash = dir_hash(&digests);
        collected.left_out.sort_by(|a, b| a.item.cmp(&b.item));
        Ok(collected)
    }

    fn rules(
        &self,
        guard: &Guard<'_>,
        input: &Path,
        revision: &str,
        selection: &Selection,
        collected: &mut Collected,
    ) {
        let dir = input.join("rules");
        let Ok(entries) = self.fs.read_dir(&dir) else {
            return;
        };
        for entry in entries {
            let file_name = entry.text();
            let Some(name) = file_name.strip_suffix(".md") else {
                continue;
            };
            let item = format!("rules/{file_name}");
            if entry.kind != EntryKind::File {
                if entry.kind == EntryKind::Link {
                    collected.left(item, RefusedWhy::Link);
                }
                continue;
            }
            if !selection.takes_rule(name) {
                continue;
            }
            let Some((bytes, mode)) =
                self.read(guard, &dir.join(&entry.name), &item, TEXT_LIMIT, collected)
            else {
                continue;
            };
            let root = match parse_front_matter(&bytes) {
                Ok(front) => front
                    .as_ref()
                    .and_then(|front| front.get("root"))
                    .is_some_and(|root| *root == Value::Bool(true)),
                Err(()) => {
                    collected.left(item, RefusedWhy::Invalid);
                    continue;
                }
            };
            // A root rule of ADE's source stays out: the layer never competes with the owner's
            // root rules file.
            if root {
                collected.root_rules.push(name.to_owned());
                continue;
            }
            let Some(marked) = with_marker(&bytes, &marker(name, revision)) else {
                collected.left(item, RefusedWhy::Invalid);
                continue;
            };
            collected.items.rules.insert(name.to_owned());
            collected.files.push(OutFile {
                rel: item,
                bytes: marked,
                mode,
            });
        }
    }

    fn skills(
        &self,
        guard: &Guard<'_>,
        input: &Path,
        selection: &Selection,
        collected: &mut Collected,
    ) {
        let dir = input.join("skills");
        let Ok(entries) = self.fs.read_dir(&dir) else {
            return;
        };
        for entry in entries {
            let name = entry.text();
            let item = format!("skills/{name}");
            if let Some(rule) = refused_name(&name) {
                collected.left(item, RefusedWhy::Credential(rule));
                continue;
            }
            if entry.kind != EntryKind::Dir {
                if entry.kind == EntryKind::Link {
                    collected.left(item, RefusedWhy::Link);
                }
                continue;
            }
            if !selection.takes_skill(&name) {
                continue;
            }
            let mut files = Vec::new();
            let mut skipped = Vec::new();
            self.skill_folder(
                guard,
                &dir.join(&entry.name),
                &item,
                0,
                &mut files,
                &mut skipped,
            );
            collected.left_out.extend(skipped);
            if files
                .iter()
                .any(|file| file.rel == format!("{item}/SKILL.md"))
            {
                collected.items.skills.insert(name);
                collected.files.extend(files);
            } else {
                collected.left(item, RefusedWhy::Invalid);
            }
        }
    }

    fn skill_folder(
        &self,
        guard: &Guard<'_>,
        dir: &Path,
        prefix: &str,
        depth: usize,
        files: &mut Vec<OutFile>,
        skipped: &mut Vec<RefusedItem>,
    ) {
        let Ok(entries) = self.fs.read_dir(dir) else {
            return skipped.push(RefusedItem {
                item: prefix.to_owned(),
                why: RefusedWhy::Invalid,
            });
        };
        for entry in entries {
            let item = format!("{prefix}/{}", entry.text());
            let path = dir.join(&entry.name);
            if let Some(rule) = refused_name(&entry.text()) {
                note(skipped, item, RefusedWhy::Credential(rule));
                continue;
            }
            match entry.kind {
                EntryKind::Link => note(skipped, item, RefusedWhy::Link),
                EntryKind::Other => note(skipped, item, RefusedWhy::Invalid),
                EntryKind::Dir if depth >= DEPTH_LIMIT => note(skipped, item, RefusedWhy::TooLarge),
                EntryKind::Dir => match guard.admit(&path) {
                    Ok(resolved) => {
                        self.skill_folder(guard, &resolved, &item, depth + 1, files, skipped)
                    }
                    Err(rule) => note(skipped, item, RefusedWhy::Credential(rule)),
                },
                EntryKind::File => {
                    let mut probe = Collected::default();
                    match self.read(guard, &path, &item, SKILL_FILE_LIMIT, &mut probe) {
                        Some((bytes, mode)) => files.push(OutFile {
                            rel: item,
                            bytes,
                            mode,
                        }),
                        None => skipped.extend(probe.left_out),
                    }
                }
            }
        }
    }

    /// Reads one file after the guard admitted it, from the path the guard resolved.
    fn read(
        &self,
        guard: &Guard<'_>,
        path: &Path,
        item: &str,
        limit: usize,
        collected: &mut Collected,
    ) -> Option<(Vec<u8>, u32)> {
        let resolved = match guard.admit(path) {
            Ok(resolved) => resolved,
            Err(rule) => {
                collected.left(item.to_owned(), RefusedWhy::Credential(rule));
                return None;
            }
        };
        let mode = self
            .fs
            .metadata(&resolved)
            .map(|meta| meta.mode)
            .unwrap_or(0);
        match self.fs.read(&resolved, limit as u64) {
            Ok(bytes) => Some((bytes, mode)),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                collected.left(item.to_owned(), RefusedWhy::TooLarge);
                None
            }
            Err(_) => {
                collected.left(item.to_owned(), RefusedWhy::Invalid);
                None
            }
        }
    }
}

fn note(list: &mut Vec<RefusedItem>, item: String, why: RefusedWhy) {
    list.push(RefusedItem { item, why });
}

#[derive(Default)]
struct Collected {
    files: Vec<OutFile>,
    items: LayerItems,
    root_rules: Vec<String>,
    left_out: Vec<RefusedItem>,
    hash: String,
}

impl Collected {
    fn left(&mut self, item: String, why: RefusedWhy) {
        self.left_out.push(RefusedItem { item, why });
    }
}

/// `rules/<name>.md` and `skills/<name>/` of a layer folder, by name.
pub fn list_items(fs: &dyn HomeFs, layer: &Path) -> LayerItems {
    let mut items = LayerItems::default();
    for (folder, want, names) in [
        ("rules", EntryKind::File, &mut items.rules),
        ("skills", EntryKind::Dir, &mut items.skills),
    ] {
        for entry in fs.read_dir(&layer.join(folder)).unwrap_or_default() {
            let name = entry.text();
            if entry.kind != want {
                continue;
            }
            match folder {
                "rules" => {
                    if let Some(stem) = name.strip_suffix(".md") {
                        names.insert(stem.to_owned());
                    }
                }
                _ => {
                    names.insert(name);
                }
            }
        }
    }
    items
}

/// The rule with the marker line as the first line of its body: after the front matter when it has
/// one, else at the very start. `None` for text that is not UTF-8. Line endings are kept.
pub fn with_marker(bytes: &[u8], marker: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (bom, text) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    let mut head = 0;
    let mut lines = text.split_inclusive('\n');
    if lines.next().map(|line| line.trim_end()) == Some("---") {
        head = text.split_inclusive('\n').next().map_or(0, str::len);
        let mut closed = false;
        for line in lines {
            head += line.len();
            if matches!(line.trim_end(), "---" | "...") {
                closed = true;
                break;
            }
        }
        if !closed {
            return None;
        }
    }
    let (front, body) = text.split_at(head);
    // A front matter whose last line has no line break cannot take a line after it.
    let front = if !front.is_empty() && !front.ends_with('\n') {
        format!("{front}\n")
    } else {
        front.to_owned()
    };
    Some(format!("{bom}{front}{marker}\n{body}").into_bytes())
}

fn remove_tree(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Writes `files` into the folder `next` and exchanges it with the live layer folder. Returns the
/// leftovers it could not remove.
fn publish(layer: &LayerPaths, files: &[OutFile]) -> Result<Vec<String>, ProjectionError> {
    let io_error = |what: &str| ProjectionError::new(Reason::Io, what.to_owned());
    remove_tree(&layer.next).map_err(|_| io_error("layer.next"))?;
    std::fs::create_dir_all(&layer.next).map_err(|_| io_error("layer.next"))?;
    for file in files {
        let path = layer.next.join(&file.rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| io_error(&file.rel))?;
        }
        std::fs::write(&path, &file.bytes).map_err(|_| io_error(&file.rel))?;
        ade_platform::set_permission_bits(&path, file.mode).map_err(|_| io_error(&file.rel))?;
    }
    let result = swap_in(&layer.next, &layer.layer);
    if result.is_err() {
        let _ = remove_tree(&layer.next);
    }
    result
}

/// The item of the error for an update on a file system without an atomic swap, on an OS that has
/// one: shown as "update needs a filesystem with atomic swap".
pub const NEEDS_ATOMIC_SWAP: &str = "update needs a filesystem with atomic swap";

/// Makes `next` the live folder. A live folder that is a link is refused (ADE never writes through
/// one). Linux and macOS exchange the two folders in one step, and a file system that cannot is
/// refused with the live folder in place. Elsewhere, until that platform's
/// card, the live folder is renamed aside and `next` renamed into its place, which leaves a moment
/// without the folder; every error is returned, and a failed second rename puts the old tree
/// back.
fn swap_in(next: &Path, live: &Path) -> Result<Vec<String>, ProjectionError> {
    swap_in_with(next, live, ade_platform::exchange_directories)
}

fn swap_in_with(
    next: &Path,
    live: &Path,
    exchange: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<Vec<String>, ProjectionError> {
    let io_error = |what: &str| ProjectionError::new(Reason::Io, what.to_owned());
    match std::fs::symlink_metadata(live) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            std::fs::rename(next, live).map_err(|_| io_error("layer"))?;
            return Ok(Vec::new());
        }
        Err(_) => return Err(io_error("layer")),
        Ok(meta) if meta.is_symlink() => {
            return Err(ProjectionError::new(
                Reason::Link,
                live.to_string_lossy().into_owned(),
            ));
        }
        Ok(meta) if !meta.is_dir() => return Err(io_error("layer")),
        Ok(_) => {}
    }
    let leftover = match exchange(next, live) {
        // `next` now holds the previous layer.
        Ok(()) => next.to_owned(),
        // Linux and macOS have the exchange, so a file system without it is refused with the live
        // tree untouched: a run of his Rulesync must never find its first root missing.
        Err(error)
            if error.kind() == io::ErrorKind::Unsupported
                && ade_platform::has_atomic_exchange() =>
        {
            return Err(ProjectionError::new(Reason::Io, NEEDS_ATOMIC_SWAP));
        }
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            let old: PathBuf = live.with_extension("old");
            remove_tree(&old).map_err(|_| io_error("layer.old"))?;
            std::fs::rename(live, &old).map_err(|_| io_error("layer"))?;
            if std::fs::rename(next, live).is_err() {
                return Err(match std::fs::rename(&old, live) {
                    Ok(()) => io_error("layer"),
                    Err(_) => io_error("layer (the previous layer is left at layer.old)"),
                });
            }
            old
        }
        Err(_) => return Err(io_error("layer")),
    };
    Ok(match remove_tree(&leftover) {
        Ok(()) => Vec::new(),
        Err(_) => vec![leftover.to_string_lossy().into_owned()],
    })
}

/// Empties the live layer folder and keeps it (1.5, «Отключить слой»): Rulesync fails a run whose
/// first input root is missing. Returns what the folder held and any leftover of the exchange.
pub fn empty(
    paths: &dyn Paths,
    fs: &dyn HomeFs,
) -> Result<(LayerItems, Vec<String>), ProjectionError> {
    let layer = LayerPaths::new(paths);
    let _running = LAYER_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let held = list_items(fs, &layer.layer);
    match publish(&layer, &[]) {
        Ok(failures) => Ok((held, failures)),
        Err(error) => {
            let _ = remove_tree(&layer.next);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(text: &str) -> String {
        String::from_utf8(with_marker(text.as_bytes(), "<!-- m -->").unwrap()).unwrap()
    }

    #[test]
    fn the_marker_is_the_first_line_of_the_body() {
        assert_eq!(
            marked("---\nroot: false\n---\nbody\n"),
            "---\nroot: false\n---\n<!-- m -->\nbody\n"
        );
        assert_eq!(marked("body only\n"), "<!-- m -->\nbody only\n");
        assert_eq!(marked(""), "<!-- m -->\n");
        assert_eq!(
            marked("---\r\nroot: false\r\n---\r\nbody\r\n"),
            "---\r\nroot: false\r\n---\r\n<!-- m -->\nbody\r\n"
        );
        assert_eq!(
            marked("---\nroot: false\n---"),
            "---\nroot: false\n---\n<!-- m -->\n"
        );
        assert_eq!(
            marked("\u{feff}---\na: 1\n---\nx\n"),
            "\u{feff}---\na: 1\n---\n<!-- m -->\nx\n"
        );
        // A front matter that never closes, and bytes that are not text, are not rules.
        assert!(with_marker(b"---\nroot: false\nbody\n", "m").is_none());
        assert!(with_marker(&[0xff, 0xfe], "m").is_none());
    }

    #[test]
    fn an_exchange_a_file_system_cannot_do_leaves_the_live_tree_in_place() {
        // Where the OS has the exchange, a volume without it is refused, not replaced by renames.
        if !ade_platform::has_atomic_exchange() {
            ade_platform::fixture_fs::left_out("this host has no native atomic directory exchange");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (live, next) = (dir.path().join("live"), dir.path().join("next"));
        std::fs::create_dir_all(live.join("rules")).unwrap();
        std::fs::write(live.join("rules/old.md"), "old").unwrap();
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join("new.md"), "new").unwrap();
        let error = swap_in_with(&next, &live, |_, _| {
            Err(io::Error::from(io::ErrorKind::Unsupported))
        })
        .unwrap_err();
        assert_eq!(error.item.as_deref(), Some(NEEDS_ATOMIC_SWAP));
        assert_eq!(
            std::fs::read_to_string(live.join("rules/old.md")).unwrap(),
            "old"
        );
        assert!(!live.with_extension("old").exists());
        assert!(next.join("new.md").exists());
    }
}
