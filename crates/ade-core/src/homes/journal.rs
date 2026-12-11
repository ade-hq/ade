//! The activation journal (1.8 step 2): per target the pre-image hash and bytes (for a key target,
//! the key's value) and the post-image hash, written before the first rename and deleted at the
//! commit. The pre-image bytes live only until then. One file per account,
//! `<data>/projection/<account id>/journal`, private to the OS user.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use ade_platform::Paths;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::{
    ProjectionError, Reason, Scope, TargetId, TargetKind,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::{FILE_LIMIT, Probe, parse_document, value_at},
    project::{DirFile, account_component},
};

const FORMAT: u64 = 1;
const JOURNAL_LIMIT: u64 = 256 * 1024 * 1024;
const DEPTH_LIMIT: usize = 32;

/// What a target holds, by content hash: nothing, or content with the hash and, for a whole
/// file, its mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Absent,
    Present { hash: String, mode: Option<u32> },
}

impl Content {
    /// Whether a live probe shows exactly this content. A link, a refused entry or an unreadable
    /// target never matches.
    pub fn matches(&self, probe: &Probe) -> bool {
        match (self, probe) {
            (Content::Absent, Probe::Absent) => true,
            (
                Content::Present { hash, mode },
                Probe::Present {
                    hash: found,
                    mode: found_mode,
                },
            ) => hash == found && (mode.is_none() || mode == found_mode),
            _ => false,
        }
    }

    pub fn from_probe(probe: &Probe) -> Option<Content> {
        match probe {
            Probe::Absent => Some(Content::Absent),
            Probe::Present { hash, mode } => Some(Content::Present {
                hash: hash.clone(),
                mode: *mode,
            }),
            Probe::Link | Probe::Blocked { .. } => None,
        }
    }

    pub fn hash(&self) -> Option<&str> {
        match self {
            Content::Absent => None,
            Content::Present { hash, .. } => Some(hash),
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Content::Absent => Value::Null,
            Content::Present { hash, mode } => json!({"hash": hash, "mode": mode}),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value.is_null() {
            return Some(Content::Absent);
        }
        let mode = match value.get("mode")? {
            Value::Null => None,
            number => Some(u32::try_from(number.as_u64()?).ok()?),
        };
        Some(Content::Present {
            hash: value.get("hash")?.as_str()?.to_owned(),
            mode,
        })
    }
}

/// The bytes of a target, held to put a pre-image back.
#[derive(Debug, Clone, PartialEq)]
pub enum Image {
    File { bytes: Vec<u8>, mode: u32 },
    Dir(Vec<DirFile>),
    Key(Value),
}

impl Image {
    fn to_json(&self) -> Value {
        match self {
            Image::File { bytes, mode } => {
                json!({"file": {"bytes": STANDARD.encode(bytes), "mode": mode}})
            }
            Image::Dir(files) => json!({"dir": files.iter().map(|file| json!({
                "path": file.path, "mode": file.mode, "bytes": STANDARD.encode(&file.bytes),
            })).collect::<Vec<_>>()}),
            Image::Key(value) => json!({ "key": value }),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        if let Some(file) = value.get("file") {
            return Some(Image::File {
                bytes: STANDARD.decode(file.get("bytes")?.as_str()?).ok()?,
                mode: u32::try_from(file.get("mode")?.as_u64()?).ok()?,
            });
        }
        if let Some(files) = value.get("dir") {
            return files
                .as_array()?
                .iter()
                .map(|file| {
                    Some(DirFile {
                        path: file.get("path")?.as_str()?.to_owned(),
                        mode: u32::try_from(file.get("mode")?.as_u64()?).ok()?,
                        bytes: STANDARD.decode(file.get("bytes")?.as_str()?).ok()?,
                    })
                })
                .collect::<Option<Vec<_>>>()
                .map(Image::Dir);
        }
        value.get("key").cloned().map(Image::Key)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JournalEntry {
    pub id: TargetId,
    pub kind: TargetKind,
    pub scope: Scope,
    pub pre: Content,
    /// The pre-image's bytes; `None` when the target was absent.
    pub pre_image: Option<Image>,
    pub post: Content,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Journal {
    pub account_id: String,
    /// The manifest number the activation would commit.
    pub n: u64,
    pub entries: Vec<JournalEntry>,
}

impl Journal {
    fn to_json(&self) -> Value {
        json!({
            "format": FORMAT,
            "account": self.account_id,
            "n": self.n,
            "entries": self.entries.iter().map(|entry| json!({
                "path": entry.id.path,
                "key_path": entry.id.key_path,
                "kind": entry.kind.name(),
                "scope": entry.scope.name(),
                "pre": entry.pre.to_json(),
                "pre_image": entry.pre_image.as_ref().map(Image::to_json),
                "post": entry.post.to_json(),
            })).collect::<Vec<_>>(),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value.get("format")?.as_u64()? != FORMAT {
            return None;
        }
        let entries = value
            .get("entries")?
            .as_array()?
            .iter()
            .map(|entry| {
                let key_path = match entry.get("key_path")? {
                    Value::Null => None,
                    Value::Array(segments) => Some(
                        segments
                            .iter()
                            .map(|segment| segment.as_str().map(str::to_owned))
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    _ => return None,
                };
                let kind = match entry.get("kind")?.as_str()? {
                    "file" => TargetKind::File,
                    "dir" => TargetKind::Dir,
                    "key" => TargetKind::Key,
                    _ => return None,
                };
                let pre_image = match entry.get("pre_image")? {
                    Value::Null => None,
                    image => Some(Image::from_json(image)?),
                };
                Some(JournalEntry {
                    id: TargetId {
                        path: entry.get("path")?.as_str()?.to_owned(),
                        key_path,
                    },
                    kind,
                    scope: Scope::parse(entry.get("scope")?.as_str()?)?,
                    pre: Content::from_json(entry.get("pre")?)?,
                    pre_image,
                    post: Content::from_json(entry.get("post")?)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Journal {
            account_id: value.get("account")?.as_str()?.to_owned(),
            n: value.get("n")?.as_u64()?,
            entries,
        })
    }
}

/// The journal file of each account, beside its manifests in `<data>/projection`.
pub struct JournalStore {
    root: PathBuf,
    paths: Arc<dyn Paths>,
}

impl JournalStore {
    /// `root` is `<data>/projection`, the folder of the manifest store.
    pub fn new(root: PathBuf, paths: Arc<dyn Paths>) -> Self {
        JournalStore { root, paths }
    }

    pub fn path(&self, account_id: &str) -> Result<PathBuf, ProjectionError> {
        Ok(self
            .root
            .join(account_component(account_id)?)
            .join("journal"))
    }

    /// Writes the journal durably. An existing journal is never replaced: it is recovered first.
    pub fn write(&self, journal: &Journal) -> Result<(), ProjectionError> {
        let failed = |_| ProjectionError::new(Reason::Io, "journal");
        let path = self.path(&journal.account_id)?;
        let dir = path.parent().expect("the journal has a folder").to_owned();
        self.paths.ensure_private_dir(&self.root).map_err(failed)?;
        self.paths.ensure_private_dir(&dir).map_err(failed)?;
        let temporary = dir.join("journal.tmp");
        let _ = std::fs::remove_file(&temporary);
        let mut file = self.paths.create_private_file(&temporary).map_err(failed)?;
        let bytes = serde_json::to_vec(&journal.to_json())
            .map_err(|_| ProjectionError::new(Reason::Io, "journal"))?;
        file.write_all(&bytes)
            .map_err(|_| ProjectionError::new(Reason::Io, "journal"))?;
        self.paths.sync_file(&file).map_err(failed)?;
        drop(file);
        self.paths.durable_rename(&temporary, &path).map_err(failed)
    }

    pub fn read(&self, account_id: &str) -> Result<Option<Journal>, ProjectionError> {
        let path = self.path(account_id)?;
        let bytes = match super::StdFs::new(Arc::clone(&self.paths)).read(&path, JOURNAL_LIMIT) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ProjectionError::new(Reason::Io, "journal")),
        };
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| Journal::from_json(&value))
            .filter(|journal| journal.account_id == account_id)
            .map(Some)
            .ok_or_else(|| ProjectionError::new(Reason::Io, "journal"))
    }

    pub fn delete(&self, account_id: &str) -> Result<(), ProjectionError> {
        let path = self.path(account_id)?;
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(ProjectionError::new(Reason::Io, "journal")),
        }
        self.paths
            .sync_dir(path.parent().expect("the journal has a folder"))
            .map_err(|_| ProjectionError::new(Reason::Io, "journal"))
    }
}

/// Reads a live target's bytes for the journal, through the credential guard under `root`. A link
/// or a refused entry stops: such a target never reaches the journal (1.9).
pub fn capture(
    fs: &dyn HomeFs,
    root: &Path,
    kind: TargetKind,
    path: &Path,
    key_path: Option<&[String]>,
) -> Result<Option<Image>, ProjectionError> {
    let name = || path.to_string_lossy().into_owned();
    let meta = match fs.metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ProjectionError::new(Reason::Io, name())),
    };
    if meta.kind == EntryKind::Link {
        return Err(ProjectionError::new(Reason::Link, name()));
    }
    let guard = Guard::new(fs, root);
    let resolved = guard
        .admit(path)
        .map_err(|_| ProjectionError::new(Reason::Guard, name()))?;
    match kind {
        TargetKind::File => {
            let bytes = fs
                .read(&resolved, FILE_LIMIT)
                .map_err(|_| ProjectionError::new(Reason::Io, name()))?;
            Ok(Some(Image::File {
                bytes,
                mode: meta.mode,
            }))
        }
        TargetKind::Dir => {
            let mut files = Vec::new();
            collect(fs, &guard, &resolved, "", 0, &mut files)?;
            Ok(Some(Image::Dir(files)))
        }
        TargetKind::Key => {
            let bytes = fs
                .read(&resolved, FILE_LIMIT)
                .map_err(|_| ProjectionError::new(Reason::Io, name()))?;
            let document = parse_document(path, &bytes)
                .ok_or_else(|| ProjectionError::new(Reason::Io, name()))?;
            Ok(value_at(&document, key_path.unwrap_or(&[]))
                .cloned()
                .map(Image::Key))
        }
    }
}

fn collect(
    fs: &dyn HomeFs,
    guard: &Guard<'_>,
    dir: &Path,
    prefix: &str,
    depth: usize,
    files: &mut Vec<DirFile>,
) -> Result<(), ProjectionError> {
    let entries = fs
        .read_dir(dir)
        .map_err(|_| ProjectionError::new(Reason::Io, prefix.trim_end_matches('/')))?;
    for entry in entries {
        let relative = format!("{prefix}{}", entry.text());
        let path = dir.join(&entry.name);
        match entry.kind {
            EntryKind::Link => return Err(ProjectionError::new(Reason::Link, relative)),
            EntryKind::Other => return Err(ProjectionError::new(Reason::Guard, relative)),
            EntryKind::File => {
                let resolved = guard
                    .admit(&path)
                    .map_err(|_| ProjectionError::new(Reason::Guard, relative.clone()))?;
                let mode = fs
                    .metadata(&path)
                    .map_err(|_| ProjectionError::new(Reason::Io, relative.clone()))?
                    .mode;
                let bytes = fs
                    .read(&resolved, FILE_LIMIT)
                    .map_err(|_| ProjectionError::new(Reason::Io, relative.clone()))?;
                files.push(DirFile {
                    path: relative,
                    mode,
                    bytes,
                });
            }
            EntryKind::Dir => {
                if depth >= DEPTH_LIMIT {
                    return Err(ProjectionError::new(Reason::Guard, relative));
                }
                guard
                    .admit(&path)
                    .map_err(|_| ProjectionError::new(Reason::Guard, relative.clone()))?;
                collect(fs, guard, &path, &format!("{relative}/"), depth + 1, files)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_round_trips_with_every_image_kind() {
        let journal = Journal {
            account_id: "0193f0e8-1111-7222-8333-444455556666".into(),
            n: 2,
            entries: vec![
                JournalEntry {
                    id: TargetId::file("/h/CLAUDE.md"),
                    kind: TargetKind::File,
                    scope: Scope::CreatedHome,
                    pre: Content::Present {
                        hash: "aa".into(),
                        mode: Some(0o644),
                    },
                    pre_image: Some(Image::File {
                        bytes: b"old\n".to_vec(),
                        mode: 0o644,
                    }),
                    post: Content::Present {
                        hash: "bb".into(),
                        mode: Some(0o600),
                    },
                },
                JournalEntry {
                    id: TargetId::file("/h/skills/demo"),
                    kind: TargetKind::Dir,
                    scope: Scope::CreatedHome,
                    pre: Content::Present {
                        hash: "cc".into(),
                        mode: None,
                    },
                    pre_image: Some(Image::Dir(vec![DirFile {
                        path: "SKILL.md".into(),
                        mode: 0o644,
                        bytes: vec![0, 1, 2],
                    }])),
                    post: Content::Absent,
                },
                JournalEntry {
                    id: TargetId::key("/h/.claude.json", &["mcpServers", "alpha"]),
                    kind: TargetKind::Key,
                    scope: Scope::CreatedHome,
                    pre: Content::Absent,
                    pre_image: None,
                    post: Content::Present {
                        hash: "dd".into(),
                        mode: None,
                    },
                },
            ],
        };
        assert_eq!(Journal::from_json(&journal.to_json()), Some(journal));
    }

    #[test]
    fn content_matches_hash_and_a_recorded_mode_only() {
        let content = Content::Present {
            hash: "aa".into(),
            mode: Some(0o644),
        };
        assert!(content.matches(&Probe::Present {
            hash: "aa".into(),
            mode: Some(0o644)
        }));
        assert!(!content.matches(&Probe::Present {
            hash: "aa".into(),
            mode: Some(0o664)
        }));
        assert!(!content.matches(&Probe::Link));
        assert!(Content::Absent.matches(&Probe::Absent));
        assert!(
            Content::Present {
                hash: "aa".into(),
                mode: None
            }
            .matches(&Probe::Present {
                hash: "aa".into(),
                mode: None
            })
        );
    }
}
