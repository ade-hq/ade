//! Content hashes (1.6) and the read-only probe of a live target. Every comparison hashes
//! content; size and modification time are never read. Each path passes the credential guard
//! before it is opened, and an entry the guard refuses, or a link, is named and never opened.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    TargetKind,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    jsonc,
};

/// The largest file a hash or a key read opens.
pub const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const DEPTH_LIMIT: usize = 32;

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// The mode that enters a hash: the permission bits (1.6 records each file's mode, and a change
/// of mode alone is a foreign write).
pub fn hashed_mode(mode: u32) -> u32 {
    mode & 0o7777
}

/// One regular file of a directory target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDigest {
    /// Relative to the directory, with `/` separators.
    pub path: String,
    pub mode: u32,
    pub sha256: String,
}

/// SHA-256 of the sorted list of relative path, mode and SHA-256 of each regular file (1.6).
pub fn dir_hash(files: &[FileDigest]) -> String {
    let mut sorted: Vec<&FileDigest> = files.iter().collect();
    sorted.sort_by(|left, right| left.path.as_bytes().cmp(right.path.as_bytes()));
    let mut text = String::new();
    for file in sorted {
        text.push_str(&format!(
            "{}\0{:o}\0{}\n",
            file.path,
            hashed_mode(file.mode),
            file.sha256
        ));
    }
    sha256_hex(text.as_bytes())
}

/// The serialization of a key target's value that is hashed: sorted keys, no white space.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

pub fn value_hash(value: &Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

/// An entry the guard (or the shape of the entry) refuses. `name` is the listed name or the path
/// relative to the target, never content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub name: String,
    pub why: &'static str,
}

/// The state of one live target, read without changing anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Absent,
    /// The target itself is a link: treated as removed, never followed (1.9).
    Link,
    Present {
        hash: String,
        /// The file mode of a `file` target.
        mode: Option<u32>,
    },
    /// An entry was refused or is a link: the target is paused by name and was not hashed.
    Blocked {
        refused: Vec<Refusal>,
        links: Vec<String>,
    },
}

fn blocked(name: &str, why: &'static str) -> Probe {
    Probe::Blocked {
        refused: vec![Refusal {
            name: name.to_owned(),
            why,
        }],
        links: Vec::new(),
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// `root` is the folder the target belongs to (the account's home, or the user's home for a
/// sidecar or shared row): the resolved target must stay under it.
pub fn probe(
    fs: &dyn HomeFs,
    root: &Path,
    kind: TargetKind,
    path: &Path,
    key_path: Option<&[String]>,
) -> Probe {
    probe_with_size(fs, root, kind, path, key_path).0
}

/// The guarded probe and the number of bytes it hashed. A key uses canonical JSON.
pub fn probe_with_size(
    fs: &dyn HomeFs,
    root: &Path,
    kind: TargetKind,
    path: &Path,
    key_path: Option<&[String]>,
) -> (Probe, Option<u64>) {
    let mut size = 0;
    let result = match kind {
        TargetKind::File => measure_file(fs, root, path, &mut size),
        TargetKind::Dir => measure_dir(fs, root, path, &mut size),
        TargetKind::Key => measure_key(fs, root, path, key_path.unwrap_or(&[]), &mut size),
    };
    let size = matches!(result, Probe::Present { .. }).then_some(size);
    (result, size)
}

/// Looks at the entry without opening it. `Ok` carries a regular file or directory.
fn stat(fs: &dyn HomeFs, path: &Path, want: EntryKind) -> Result<super::fs::Meta, Probe> {
    match fs.metadata(path) {
        Ok(meta) if meta.kind == EntryKind::Link => Err(Probe::Link),
        Ok(meta) if meta.kind == want => Ok(meta),
        Ok(_) => Err(blocked(
            &display_name(path),
            if want == EntryKind::Dir {
                "not a directory"
            } else {
                "not a regular file"
            },
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Probe::Absent),
        Err(_) => Err(blocked(&display_name(path), "cannot be read")),
    }
}

pub fn probe_file(fs: &dyn HomeFs, root: &Path, path: &Path) -> Probe {
    measure_file(fs, root, path, &mut 0)
}

fn measure_file(fs: &dyn HomeFs, root: &Path, path: &Path, size: &mut u64) -> Probe {
    let meta = match stat(fs, path, EntryKind::File) {
        Ok(meta) => meta,
        Err(probe) => return probe,
    };
    let resolved = match Guard::new(fs, root).admit(path) {
        Ok(resolved) => resolved,
        Err(rule) => return blocked(&display_name(path), rule),
    };
    match fs.read(&resolved, FILE_LIMIT) {
        Ok(bytes) => {
            *size = bytes.len() as u64;
            Probe::Present {
                hash: sha256_hex(&bytes),
                mode: Some(meta.mode),
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Probe::Absent,
        Err(_) => blocked(&display_name(path), "cannot be read"),
    }
}

pub fn probe_dir(fs: &dyn HomeFs, root: &Path, path: &Path) -> Probe {
    measure_dir(fs, root, path, &mut 0)
}

fn measure_dir(fs: &dyn HomeFs, root: &Path, path: &Path, size: &mut u64) -> Probe {
    if let Err(probe) = stat(fs, path, EntryKind::Dir) {
        return probe;
    }
    let resolved = match Guard::new(fs, root).admit(path) {
        Ok(resolved) => resolved,
        Err(rule) => return blocked(&display_name(path), rule),
    };
    let mut files = Vec::new();
    let mut refused = Vec::new();
    let mut links = Vec::new();
    let guard = Guard::new(fs, root);
    walk(
        &guard,
        fs,
        &resolved,
        "",
        0,
        &mut files,
        &mut refused,
        &mut links,
        size,
    );
    if refused.is_empty() && links.is_empty() {
        Probe::Present {
            hash: dir_hash(&files),
            mode: None,
        }
    } else {
        Probe::Blocked { refused, links }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk(
    guard: &Guard<'_>,
    fs: &dyn HomeFs,
    dir: &Path,
    prefix: &str,
    depth: usize,
    files: &mut Vec<FileDigest>,
    refused: &mut Vec<Refusal>,
    links: &mut Vec<String>,
    size: &mut u64,
) {
    let entries = match fs.read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => {
            refused.push(Refusal {
                name: prefix.trim_end_matches('/').to_owned(),
                why: "cannot be listed",
            });
            return;
        }
    };
    for entry in entries {
        let relative = format!("{prefix}{}", entry.text());
        let path = dir.join(&entry.name);
        match entry.kind {
            EntryKind::Link => links.push(relative),
            EntryKind::Other => refused.push(Refusal {
                name: relative,
                why: "not a regular file",
            }),
            EntryKind::File => {
                let resolved = match guard.admit(&path) {
                    Ok(resolved) => resolved,
                    Err(rule) => {
                        refused.push(Refusal {
                            name: relative,
                            why: rule,
                        });
                        continue;
                    }
                };
                let mode = fs.metadata(&path).map(|meta| meta.mode).unwrap_or(0);
                match fs.read(&resolved, FILE_LIMIT) {
                    Ok(bytes) => {
                        *size += bytes.len() as u64;
                        files.push(FileDigest {
                            path: relative,
                            mode,
                            sha256: sha256_hex(&bytes),
                        });
                    }
                    Err(_) => refused.push(Refusal {
                        name: relative,
                        why: "cannot be read",
                    }),
                }
            }
            EntryKind::Dir => {
                if let Err(rule) = guard.admit(&path) {
                    refused.push(Refusal {
                        name: relative,
                        why: rule,
                    });
                } else if depth >= DEPTH_LIMIT {
                    refused.push(Refusal {
                        name: relative,
                        why: "nested too deep",
                    });
                } else {
                    walk(
                        guard,
                        fs,
                        &path,
                        &format!("{relative}/"),
                        depth + 1,
                        files,
                        refused,
                        links,
                        size,
                    );
                }
            }
        }
    }
}

/// Parses a mixed file of a client home: TOML for `.toml`, JSON (comments allowed) otherwise.
pub fn parse_document(path: &Path, bytes: &[u8]) -> Option<Value> {
    if path
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        let table: toml::Table = toml::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
        return serde_json::to_value(table).ok();
    }
    jsonc::parse(bytes)
}

/// The value at `key_path` from the document root, if there is one.
pub fn value_at<'a>(document: &'a Value, key_path: &[String]) -> Option<&'a Value> {
    key_path
        .iter()
        .try_fold(document, |value, segment| value.get(segment.as_str()))
}

pub fn probe_key(fs: &dyn HomeFs, root: &Path, path: &Path, key_path: &[String]) -> Probe {
    measure_key(fs, root, path, key_path, &mut 0)
}

fn measure_key(
    fs: &dyn HomeFs,
    root: &Path,
    path: &Path,
    key_path: &[String],
    size: &mut u64,
) -> Probe {
    if let Err(probe) = stat(fs, path, EntryKind::File) {
        return probe;
    }
    let resolved = match Guard::new(fs, root).admit(path) {
        Ok(resolved) => resolved,
        Err(rule) => return blocked(&display_name(path), rule),
    };
    let bytes = match fs.read(&resolved, FILE_LIMIT) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Probe::Absent,
        Err(_) => return blocked(&display_name(path), "cannot be read"),
    };
    let Some(document) = parse_document(path, &bytes) else {
        return blocked(&display_name(path), "cannot be parsed");
    };
    match value_at(&document, key_path) {
        Some(value) => {
            let canonical = canonical_json(value);
            *size = canonical.len() as u64;
            Probe::Present {
                hash: sha256_hex(canonical.as_bytes()),
                mode: None,
            }
        }
        None => Probe::Absent,
    }
}

/// The digest of a scratch tree as the engine computes it: every entry is read through the
/// credential guard under `root`, a link or a refused name stops it, and nothing is followed.
/// Returns the listed name that stopped it on failure.
pub fn digest_tree(fs: &dyn HomeFs, root: &Path) -> Result<String, String> {
    fn visit(
        guard: &Guard<'_>,
        fs: &dyn HomeFs,
        dir: &Path,
        prefix: &str,
        depth: usize,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let entries = fs
            .read_dir(dir)
            .map_err(|_| prefix.trim_end_matches('/').to_owned())?;
        for entry in entries {
            let relative = format!("{prefix}{}", entry.text());
            let path = dir.join(&entry.name);
            let resolved = guard.admit(&path).map_err(|_| relative.clone())?;
            match entry.kind {
                EntryKind::File => {
                    let mode = fs.metadata(&path).map(|meta| meta.mode).unwrap_or(0);
                    let bytes = fs
                        .read(&resolved, FILE_LIMIT)
                        .map_err(|_| relative.clone())?;
                    lines.push(format!(
                        "F {relative} {:o} {}",
                        hashed_mode(mode),
                        sha256_hex(&bytes)
                    ));
                }
                EntryKind::Dir if depth < DEPTH_LIMIT => {
                    lines.push(format!("D {relative}"));
                    visit(guard, fs, &path, &format!("{relative}/"), depth + 1, lines)?;
                }
                _ => return Err(relative),
            }
        }
        Ok(())
    }
    let guard = Guard::new(fs, root);
    let mut lines = Vec::new();
    visit(&guard, fs, root, "", 0, &mut lines)?;
    lines.sort();
    Ok(sha256_hex(lines.join("\n").as_bytes()))
}

/// A fixture digest of a whole tree, links and modes included: it proves that a run changed
/// nothing under a root. It reads through the real file system and follows nothing, so it is for
/// tests only; the engine hashes through [`digest_tree`].
pub fn tree_digest(root: &Path) -> io::Result<String> {
    let mut lines = Vec::new();
    collect(root, root, &mut lines)?;
    lines.sort();
    Ok(sha256_hex(lines.join("\n").as_bytes()))
}

fn collect(root: &Path, dir: &Path, lines: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path: PathBuf = entry.path();
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let metadata = fs::symlink_metadata(&path)?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            lines.push(format!("L {relative} {}", fs::read_link(&path)?.display()));
        } else if file_type.is_dir() {
            lines.push(format!("D {relative}"));
            collect(root, &path, lines)?;
        } else {
            let mode = ade_platform::permission_bits(&metadata);
            lines.push(format!(
                "F {relative} {mode:o} {}",
                sha256_hex(&fs::read(&path)?)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn canonical_json_sorts_keys_and_drops_white_space() {
        let left = json!({"b": [1, {"y": true, "x": null}], "a": "s"});
        let right = json!({"a": "s", "b": [1, {"x": null, "y": true}]});
        assert_eq!(
            canonical_json(&left),
            r#"{"a":"s","b":[1,{"x":null,"y":true}]}"#
        );
        assert_eq!(value_hash(&left), value_hash(&right));
        assert_ne!(value_hash(&left), value_hash(&json!({"a": "t"})));
    }

    #[test]
    fn a_directory_hash_ignores_order_but_not_content_or_any_permission_bit() {
        let file = |path: &str, mode: u32, body: &str| FileDigest {
            path: path.into(),
            mode,
            sha256: sha256_hex(body.as_bytes()),
        };
        let base = dir_hash(&[file("SKILL.md", 0o644, "a"), file("run.sh", 0o755, "b")]);
        assert_eq!(
            base,
            dir_hash(&[file("run.sh", 0o755, "b"), file("SKILL.md", 0o644, "a")])
        );
        // A mode change alone, such as the group becoming able to write, changes the hash.
        assert_ne!(
            base,
            dir_hash(&[file("SKILL.md", 0o664, "a"), file("run.sh", 0o755, "b")])
        );
        assert_ne!(
            base,
            dir_hash(&[file("SKILL.md", 0o644, "a"), file("run.sh", 0o644, "b")])
        );
        assert_ne!(
            base,
            dir_hash(&[file("SKILL.md", 0o644, "c"), file("run.sh", 0o755, "b")])
        );
    }
}
