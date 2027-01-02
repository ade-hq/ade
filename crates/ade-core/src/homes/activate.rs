//! Activation of a projection, a rollback or a resolution (1.8), and journal recovery.
//!
//! ADE adds no locks. It keeps the client out by timing (the caller runs this only while no
//! process of the home runs, [`super::running`]) and finds the other writers by content: every
//! target's current content hash must equal its pre-image before the journal is written, and again
//! right before its own rename. A failed re-check stops the activation; the targets already renamed
//! go back by the recovery rule, and a target that holds anything else is a foreign write whose
//! bytes stay as found (1.9).

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

use ade_platform::Paths;
use serde_json::{Map, Value};

use super::{
    ProjectionError, Reason, Roots, Scope, TargetId, TargetKind,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::{FILE_LIMIT, Probe, parse_document, probe, value_at, value_hash},
    journal::{Content, Image, Journal, JournalEntry, JournalStore, capture},
    plan::is_plain_relative,
    project::{DirFile, Payload},
};

/// One target of an activation.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: TargetId,
    pub kind: TargetKind,
    pub scope: Scope,
    /// What the target must hold now: the active manifest's entry, absence for a new target, or
    /// the hash the owner reviewed for a paused one (1.8 step 1).
    pub pre: Content,
    /// What to write; `None` removes the target.
    pub write: Option<Payload>,
    /// The content after the write.
    pub post: Content,
}

/// What a fixture can do right before a target's last re-check: let it run, or stop the core
/// there as a crash would, leaving the journal and the renames made so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupt {
    Continue,
    Crash,
    /// The step fails as a failed sync or cleanup would (after a rename that landed).
    Fail,
}

/// The fixtures' seams: between preparing a target and its last re-check (1.8 step 3), right
/// after its rename, and between the manifest write and the journal's deletion (the commit).
pub trait Seam: Send + Sync {
    fn before_recheck(&self, _id: &TargetId) -> Interrupt {
        Interrupt::Continue
    }

    fn after_rename(&self, _id: &TargetId) -> Interrupt {
        Interrupt::Continue
    }

    fn after_commit(&self) -> Interrupt {
        Interrupt::Continue
    }
}

/// Production: nothing between the steps.
pub struct NoSeam;

impl Seam for NoSeam {}

/// A target that holds something other than ADE expected: a foreign write (1.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreign {
    pub id: TargetId,
    pub kind: TargetKind,
    pub scope: Scope,
    /// The content found; `None` when the target is a link or holds an entry the guard refuses,
    /// which is never opened.
    pub found: Option<Content>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activated {
    /// Every target holds its post-image and the journal is still there: the caller writes the
    /// manifest and then deletes the journal (1.8 step 4).
    Done,
    /// A pre-image did not match before anything was written.
    Refused(Vec<Foreign>),
    /// A re-check failed during the renames. The renamed targets went back by the recovery rule;
    /// the stopped target, and any that changed since its rename, are listed.
    Stopped(Vec<Foreign>),
}

/// The error a crash at the seam leaves: the journal stays for recovery.
pub fn interrupted() -> ProjectionError {
    ProjectionError::new(Reason::Io, "interrupted")
}

enum Put {
    Done,
    Changed(Option<Content>),
}

pub struct Activator<'a> {
    pub fs: &'a dyn HomeFs,
    pub paths: &'a dyn Paths,
    pub roots: &'a Roots,
    pub journal: &'a JournalStore,
    pub seam: &'a dyn Seam,
}

impl Activator<'_> {
    fn observe(&self, kind: TargetKind, id: &TargetId, scope: Scope) -> Probe {
        probe(
            self.fs,
            self.roots.for_scope(scope),
            kind,
            Path::new(&id.path),
            id.key_path.as_deref(),
        )
    }

    /// 1.8 steps 1 to 3. The caller has checked that the client is stopped and that no journal of
    /// the account is left (it recovers one first).
    pub fn activate(
        &self,
        account_id: &str,
        n: u64,
        steps: &[Step],
    ) -> Result<Activated, ProjectionError> {
        // Step 1: check.
        let refused: Vec<Foreign> = steps
            .iter()
            .filter_map(|step| {
                let live = self.observe(step.kind, &step.id, step.scope);
                (!step.pre.matches(&live)).then(|| Foreign {
                    id: step.id.clone(),
                    kind: step.kind,
                    scope: step.scope,
                    found: Content::from_probe(&live),
                })
            })
            .collect();
        if !refused.is_empty() {
            return Ok(Activated::Refused(refused));
        }
        if self.journal.read(account_id)?.is_some() {
            return Err(ProjectionError::new(Reason::Io, "an unrecovered journal"));
        }

        // Step 2: journal, before the first rename.
        let mut entries = Vec::new();
        for step in steps {
            let pre_image = match step.pre {
                Content::Absent => None,
                Content::Present { .. } => capture(
                    self.fs,
                    self.roots.for_scope(step.scope),
                    step.kind,
                    Path::new(&step.id.path),
                    step.id.key_path.as_deref(),
                )?,
            };
            entries.push(JournalEntry {
                id: step.id.clone(),
                kind: step.kind,
                scope: step.scope,
                pre: step.pre.clone(),
                pre_image,
                post: step.post.clone(),
            });
        }
        self.journal.write(&Journal {
            account_id: account_id.to_owned(),
            n,
            entries: entries.clone(),
        })?;

        // Step 3: target by target, each re-checked right before its rename.
        for (index, step) in steps.iter().enumerate() {
            let put = self.put(
                step.kind,
                &step.id,
                step.scope,
                step.write.as_ref(),
                &step.pre,
                &step.post,
                true,
            );
            let stopped = match put {
                Ok(Put::Done) => continue,
                Ok(Put::Changed(found)) => Foreign {
                    id: step.id.clone(),
                    kind: step.kind,
                    scope: step.scope,
                    found,
                },
                Err(error) if error == interrupted() => return Err(error),
                Err(error) => {
                    // The renamed targets go back, this one included: its rename may have landed
                    // before a failed sync or cleanup. The journal stays until each is settled.
                    let foreign = self.revert(&entries[..=index])?;
                    self.journal.delete(account_id)?;
                    if foreign.is_empty() {
                        return Err(error);
                    }
                    return Ok(Activated::Stopped(foreign));
                }
            };
            let mut foreign = vec![stopped];
            foreign.extend(self.revert(&entries[..index])?);
            self.journal.delete(account_id)?;
            return Ok(Activated::Stopped(foreign));
        }
        Ok(Activated::Done)
    }

    /// Recovery at core start, or after a stop (1.8): for each journal target, the post-image goes
    /// back to the pre-image through the same re-check, the pre-image needs nothing, and anything
    /// else is a foreign write whose bytes stay. Returns the foreign writes; the journal is gone
    /// afterwards.
    pub fn recover(&self, account_id: &str) -> Result<Vec<Foreign>, ProjectionError> {
        let Some(journal) = self.journal.read(account_id)? else {
            return Ok(Vec::new());
        };
        let foreign = self.revert(&journal.entries)?;
        self.journal.delete(account_id)?;
        Ok(foreign)
    }

    fn revert(&self, entries: &[JournalEntry]) -> Result<Vec<Foreign>, ProjectionError> {
        let mut foreign = Vec::new();
        for entry in entries.iter().rev() {
            let live = self.observe(entry.kind, &entry.id, entry.scope);
            let as_foreign = |found| Foreign {
                id: entry.id.clone(),
                kind: entry.kind,
                scope: entry.scope,
                found,
            };
            if entry.post.matches(&live) && entry.post != entry.pre {
                let write = entry.pre_image.clone().map(|image| match image {
                    Image::File { bytes, mode } => Payload::File { bytes, mode },
                    Image::Dir(files) => Payload::Dir(files),
                    Image::Key(value) => Payload::Key(value),
                });
                if let Put::Changed(found) = self.put(
                    entry.kind,
                    &entry.id,
                    entry.scope,
                    write.as_ref(),
                    &entry.post,
                    &entry.pre,
                    false,
                )? {
                    foreign.push(as_foreign(found));
                }
            } else if !entry.pre.matches(&live) {
                foreign.push(as_foreign(Content::from_probe(&live)));
            }
        }
        foreign.reverse();
        Ok(foreign)
    }

    /// Writes one target, or removes it, with the last re-check of `expect` right before the
    /// rename. A link at the target stops the write (1.1).
    #[allow(clippy::too_many_arguments)]
    fn put(
        &self,
        kind: TargetKind,
        id: &TargetId,
        scope: Scope,
        write: Option<&Payload>,
        expect: &Content,
        post: &Content,
        seam: bool,
    ) -> Result<Put, ProjectionError> {
        let path = Path::new(&id.path);
        let name = || id.path.clone();
        let io = |_: io::Error| ProjectionError::new(Reason::Io, name());
        self.refuse_links(path)?;
        if write.is_some() {
            ensure_parent(path).map_err(io)?;
        }
        // The approved root and the target's folder, by identity, before anything is staged
        // (1.1): the same two must still be there right before the rename.
        let root = self.roots.for_scope(scope);
        let anchor = self.anchor(root, path);
        let recheck = |cleanup: &dyn Fn()| -> Result<Option<Put>, ProjectionError> {
            if seam && self.seam.before_recheck(id) == Interrupt::Crash {
                cleanup();
                return Err(interrupted());
            }
            if anchor.is_none()
                || self.anchor(root, path) != anchor
                || self.refuse_links(path).is_err()
            {
                cleanup();
                return Err(ProjectionError::new(Reason::Link, name()));
            }
            let live = self.observe(kind, id, scope);
            if expect.matches(&live) {
                Ok(None)
            } else {
                cleanup();
                Ok(Some(Put::Changed(Content::from_probe(&live))))
            }
        };
        match (kind, write) {
            (TargetKind::File, Some(Payload::File { bytes, mode })) => {
                let parent = path.parent().unwrap_or(Path::new("/")).to_path_buf();
                let temporary = beside(path, "tmp");
                write_file(&temporary, bytes, *mode).map_err(io)?;
                let cleanup = || {
                    let _ = std::fs::remove_file(&temporary);
                };
                if let Some(changed) = recheck(&cleanup)? {
                    return Ok(changed);
                }
                std::fs::rename(&temporary, path).map_err(io)?;
                self.landed(seam, id)?;
                self.sync(&parent)?;
            }
            (TargetKind::File, None) => {
                if let Some(changed) = recheck(&|| {})? {
                    return Ok(changed);
                }
                remove_entry(path).map_err(io)?;
                self.sync(path.parent().unwrap_or(Path::new("/")))?;
            }
            (TargetKind::Dir, Some(Payload::Dir(files))) => {
                let fresh = beside(path, "new");
                build_dir(&fresh, files)?;
                let cleanup = || {
                    let _ = std::fs::remove_dir_all(&fresh);
                };
                if let Some(changed) = recheck(&cleanup)? {
                    return Ok(changed);
                }
                if *expect == Content::Absent {
                    match self.paths.durable_rename(&fresh, path) {
                        Ok(()) => self.landed(seam, id)?,
                        // Renamed, but the folder's flush failed: the directory is live, so it
                        // goes back with the targets before it, and the journal stays until that
                        // is done (1.8).
                        Err(ade_platform::PlatformError::NotDurable { .. }) => {
                            return Err(ProjectionError::new(Reason::Io, name()));
                        }
                        Err(_) => {
                            cleanup();
                            let live = self.observe(kind, id, scope);
                            return Ok(Put::Changed(Content::from_probe(&live)));
                        }
                    }
                } else {
                    // One step on Linux and macOS: a reader never finds the folder missing.
                    ade_platform::exchange_directories(&fresh, path).map_err(io)?;
                    self.landed(seam, id)?;
                    std::fs::remove_dir_all(&fresh).map_err(io)?;
                }
            }
            (TargetKind::Dir, None) => {
                if let Some(changed) = recheck(&|| {})? {
                    return Ok(changed);
                }
                let old = beside(path, "old");
                self.paths
                    .durable_rename(path, &old)
                    .map_err(|_| ProjectionError::new(Reason::Io, name()))?;
                std::fs::remove_dir_all(&old).map_err(io)?;
            }
            (TargetKind::Key, write) => {
                let key_path = id
                    .key_path
                    .as_deref()
                    .filter(|key_path| !key_path.is_empty())
                    .ok_or_else(|| ProjectionError::new(Reason::Io, name()))?;
                let value = match write {
                    Some(Payload::Key(value)) => Some(value),
                    None => None,
                    Some(_) => return Err(ProjectionError::new(Reason::Io, name())),
                };
                let before = self.file_bytes(path, scope)?;
                let mode = match before {
                    Some(_) => self.fs.metadata(path).map_err(io)?.mode,
                    None => 0o600,
                };
                let after = edit_document(path, before.as_deref(), key_path, value)?;
                // The new document must carry exactly the post-image at the key.
                let written = parse_document(path, &after)
                    .and_then(|document| value_at(&document, key_path).map(value_hash));
                if written.as_deref() != post.hash() {
                    return Err(ProjectionError::new(Reason::Io, name()));
                }
                let parent = path.parent().unwrap_or(Path::new("/")).to_path_buf();
                let temporary = beside(path, "tmp");
                write_file(&temporary, &after, mode).map_err(io)?;
                let cleanup = || {
                    let _ = std::fs::remove_file(&temporary);
                };
                if let Some(changed) = recheck(&cleanup)? {
                    return Ok(changed);
                }
                // The live file must still equal what was read, not only at ADE's key.
                if self.file_bytes(path, scope)? != before {
                    cleanup();
                    let live = self.observe(kind, id, scope);
                    return Ok(Put::Changed(Content::from_probe(&live)));
                }
                std::fs::rename(&temporary, path).map_err(io)?;
                self.landed(seam, id)?;
                self.sync(&parent)?;
            }
            _ => return Err(ProjectionError::new(Reason::Io, name())),
        }
        Ok(Put::Done)
    }

    /// The identity of the scope's root and of the target's folder, each a plain directory.
    fn anchor(
        &self,
        root: &Path,
        path: &Path,
    ) -> Option<(ade_platform::FileId, ade_platform::FileId)> {
        let parent = path.parent()?;
        let plain = |dir: &Path| {
            self.fs
                .metadata(dir)
                .is_ok_and(|meta| meta.kind == EntryKind::Dir)
        };
        if !plain(root) || !plain(parent) {
            return None;
        }
        Some((
            self.paths.file_id(root).ok()?,
            self.paths.file_id(parent).ok()?,
        ))
    }

    /// The fixtures' seam right after a rename landed.
    fn landed(&self, seam: bool, id: &TargetId) -> Result<(), ProjectionError> {
        if seam && self.seam.after_rename(id) == Interrupt::Fail {
            return Err(ProjectionError::new(Reason::Io, id.path.clone()));
        }
        Ok(())
    }

    fn sync(&self, dir: &Path) -> Result<(), ProjectionError> {
        self.paths
            .sync_dir(dir)
            .map_err(|_| ProjectionError::new(Reason::Io, dir.to_string_lossy().into_owned()))
    }

    /// ADE never writes through a link: neither the entry nor its folder may be one.
    fn refuse_links(&self, path: &Path) -> Result<(), ProjectionError> {
        let link = || ProjectionError::new(Reason::Link, path.to_string_lossy().into_owned());
        if self
            .fs
            .metadata(path)
            .is_ok_and(|meta| meta.kind == EntryKind::Link)
        {
            return Err(link());
        }
        if let Some(parent) = path.parent()
            && parent.exists()
            && self.fs.canonicalize(parent).ok().as_deref() != Some(parent)
        {
            return Err(link());
        }
        Ok(())
    }

    /// The whole mixed file, read through the guard; `None` when it does not exist.
    fn file_bytes(&self, path: &Path, scope: Scope) -> Result<Option<Vec<u8>>, ProjectionError> {
        let name = || path.to_string_lossy().into_owned();
        match self.fs.metadata(path) {
            Ok(meta) if meta.kind == EntryKind::File => {}
            Ok(_) => return Err(ProjectionError::new(Reason::Link, name())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ProjectionError::new(Reason::Io, name())),
        }
        let resolved = Guard::new(self.fs, self.roots.for_scope(scope))
            .admit(path)
            .map_err(|_| ProjectionError::new(Reason::Guard, name()))?;
        self.fs
            .read(&resolved, FILE_LIMIT)
            .map(Some)
            .map_err(|_| ProjectionError::new(Reason::Io, name()))
    }
}

fn ensure_parent(path: &Path) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a target without a folder"))?;
    std::fs::create_dir_all(parent)?;
    Ok(parent.to_owned())
}

/// A fresh name in the target's own folder, so a rename never crosses a file system.
pub(super) fn beside(path: &Path, tag: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{name}.ade-{tag}-{}",
        uuid::Uuid::now_v7().simple()
    ))
}

pub(super) fn write_file(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    ade_platform::set_permission_bits(path, mode)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn remove_entry(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn build_dir(dir: &Path, files: &[DirFile]) -> Result<(), ProjectionError> {
    let io = |_| ProjectionError::new(Reason::Io, dir.to_string_lossy().into_owned());
    std::fs::create_dir(dir).map_err(io)?;
    for file in files {
        if !is_plain_relative(&file.path) {
            let _ = std::fs::remove_dir_all(dir);
            return Err(ProjectionError::new(Reason::Io, file.path.clone()));
        }
        let path = dir.join(&file.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        write_file(&path, &file.bytes, file.mode).map_err(io)?;
    }
    Ok(())
}

/// The mixed file with only ADE's key changed: set to `value`, or removed. JSON keeps every other
/// key's value; TOML is edited in place, so the client's other tables, comments and layout stay.
pub fn edit_document(
    path: &Path,
    before: Option<&[u8]>,
    key_path: &[String],
    value: Option<&Value>,
) -> Result<Vec<u8>, ProjectionError> {
    let shape = || ProjectionError::new(Reason::Io, path.to_string_lossy().into_owned());
    let (last, parents) = key_path.split_last().ok_or_else(shape)?;
    if path
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        let text = match before {
            Some(bytes) => std::str::from_utf8(bytes).map_err(|_| shape())?,
            None => "",
        };
        let mut document: toml_edit::DocumentMut = text.parse().map_err(|_| shape())?;
        let mut table = document.as_table_mut();
        for segment in parents {
            let entry = table.entry(segment).or_insert_with(|| {
                let mut implicit = toml_edit::Table::new();
                implicit.set_implicit(true);
                toml_edit::Item::Table(implicit)
            });
            table = entry.as_table_mut().ok_or_else(shape)?;
        }
        match value {
            Some(value) => {
                table.insert(last, toml_item(value).ok_or_else(shape)?);
            }
            None => {
                table.remove(last);
            }
        }
        return Ok(document.to_string().into_bytes());
    }
    let mut document = match before {
        Some(bytes) => super::jsonc::parse(bytes).ok_or_else(shape)?,
        None => Value::Object(Map::new()),
    };
    let mut current = &mut document;
    for segment in parents {
        let Value::Object(map) = current else {
            return Err(shape());
        };
        current = map
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    let Value::Object(map) = current else {
        return Err(shape());
    };
    match value {
        Some(value) => {
            map.insert(last.clone(), value.clone());
        }
        None => {
            map.remove(last);
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&document).map_err(|_| shape())?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// A table for an object, a value otherwise. TOML has no null.
fn toml_item(value: &Value) -> Option<toml_edit::Item> {
    match value {
        Value::Object(map) => {
            let mut table = toml_edit::Table::new();
            for (key, value) in map {
                table.insert(key, toml_edit::Item::Value(toml_value(value)?));
            }
            Some(toml_edit::Item::Table(table))
        }
        other => Some(toml_edit::Item::Value(toml_value(other)?)),
    }
}

fn toml_value(value: &Value) -> Option<toml_edit::Value> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(flag) => (*flag).into(),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => integer.into(),
            None => number.as_f64()?.into(),
        },
        Value::String(text) => text.as_str().into(),
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items {
                array.push(toml_value(item)?);
            }
            toml_edit::Value::Array(array)
        }
        Value::Object(map) => {
            let mut inline = toml_edit::InlineTable::new();
            for (key, value) in map {
                inline.insert(key, toml_value(value)?);
            }
            toml_edit::Value::InlineTable(inline)
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_toml_key_edit_keeps_the_clients_other_tables_and_comments() {
        let before = b"# the client's own\nmodel = \"gpt\"\n\n[projects.\"/w\"]\ntrust_level = \"trusted\"\n";
        let server =
            json!({"command": "/d/bin/ade-mcp", "args": ["alpha"], "env_vars": ["ADE_MCP_ON"]});
        let key: Vec<String> = vec!["mcp_servers".into(), "alpha".into()];
        let after = edit_document(
            Path::new("/h/config.toml"),
            Some(before),
            &key,
            Some(&server),
        )
        .unwrap();
        let text = String::from_utf8(after.clone()).unwrap();
        assert!(text.starts_with("# the client's own\nmodel = \"gpt\"\n"));
        assert!(text.contains("trust_level = \"trusted\""));
        let document = parse_document(Path::new("/h/config.toml"), &after).unwrap();
        assert_eq!(value_at(&document, &key), Some(&server));
        assert_eq!(document["projects"]["/w"]["trust_level"], "trusted");

        let removed = edit_document(Path::new("/h/config.toml"), Some(&after), &key, None).unwrap();
        let document = parse_document(Path::new("/h/config.toml"), &removed).unwrap();
        assert_eq!(value_at(&document, &key), None);
        assert_eq!(document["model"], "gpt");
    }

    #[test]
    fn a_json_key_edit_touches_only_that_key() {
        let before = br#"{"userID": "x", "mcpServers": {"mine": {"command": "a"}}}"#;
        let key: Vec<String> = vec!["mcpServers".into(), "alpha".into()];
        let server = json!({"command": "npx"});
        let after = edit_document(
            Path::new("/h/.claude.json"),
            Some(before),
            &key,
            Some(&server),
        )
        .unwrap();
        let document: Value = serde_json::from_slice(&after).unwrap();
        assert_eq!(
            document,
            json!({"userID": "x", "mcpServers": {"mine": {"command": "a"}, "alpha": {"command": "npx"}}})
        );
    }

    /// Runs on every OS that can replace a folder in one step (Linux and macOS).
    #[test]
    fn a_live_folder_is_replaced_whole_and_nothing_is_left_beside_it() {
        if !ade_platform::has_atomic_exchange() {
            ade_platform::fixture_fs::left_out(
                "the product has no native atomic directory exchange on Windows",
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let paths = ade_platform::fake::test_paths(&root, "swap").unwrap();
        let home = root.join("client");
        let skill = home.join("skills/marker");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "one\n").unwrap();
        std::fs::write(skill.join("gone.txt"), "old\n").unwrap();
        let fs = crate::homes::StdFs::new(std::sync::Arc::clone(&paths));
        let roots = Roots {
            home: home.clone(),
            user_home: paths.home().to_owned(),
        };
        let journal = JournalStore::new(
            paths.dirs().data.join("projection"),
            std::sync::Arc::clone(&paths),
        );
        let activator = Activator {
            fs: &fs,
            paths: &*paths,
            roots: &roots,
            journal: &journal,
            seam: &NoSeam,
        };
        let id = TargetId::file(skill.to_str().unwrap());
        let pre = Content::from_probe(&activator.observe(TargetKind::Dir, &id, Scope::CreatedHome))
            .unwrap();
        let post = Content::Present {
            hash: crate::homes::hashing::dir_hash(&[crate::homes::hashing::FileDigest {
                path: "SKILL.md".into(),
                mode: 0o644,
                sha256: crate::homes::hashing::sha256_hex(b"two\n"),
            }]),
            mode: None,
        };
        let done = activator
            .activate(
                "0193f0e8-1111-7222-8333-444455556666",
                1,
                &[Step {
                    id,
                    kind: TargetKind::Dir,
                    scope: Scope::CreatedHome,
                    pre,
                    write: Some(Payload::Dir(vec![DirFile {
                        path: "SKILL.md".into(),
                        mode: 0o644,
                        bytes: b"two\n".to_vec(),
                    }])),
                    post,
                }],
            )
            .unwrap();
        assert_eq!(done, Activated::Done);
        assert_eq!(
            std::fs::read_to_string(skill.join("SKILL.md")).unwrap(),
            "two\n"
        );
        assert!(!skill.join("gone.txt").exists());
        let beside: Vec<_> = std::fs::read_dir(home.join("skills"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(beside, ["marker"]);
    }
}
