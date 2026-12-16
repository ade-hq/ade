//! Bounded tar extraction and the hashes checked by the package installers.
//!
//! The reader never calls `unpack`: it takes the entries one by one, accepts only plain files and
//! folders, refuses every path that leaves the destination, and creates each file new. A link is
//! skipped, refused or resolved to a regular file within the archive as the caller allows. Zip
//! archives keep the same rules (`zip.rs`).

use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use ade_platform::{HostOs, host_os};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256, Sha512};
use tar::EntryType;

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `bytes` are what the registry integrity `sha512-<base64>` names.
pub fn integrity_matches(bytes: &[u8], integrity: &str) -> bool {
    integrity
        .strip_prefix("sha512-")
        .is_some_and(|expected| STANDARD.encode(Sha512::digest(bytes)) == expected)
}

/// The SHA-256 of a regular file (a link is refused), read in blocks.
pub fn file_sha256(path: &Path) -> io::Result<String> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            break;
        }
        hasher.update(&block[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Links {
    Skip,
    Refuse,
    WithinArchive,
}

pub struct Rule<'a> {
    /// Drop the archive's first path component (`package/`, `node-v24.24.0-linux-x64/`).
    pub strip_first: bool,
    /// Keep only these paths (after stripping); `None` keeps everything.
    pub only: Option<&'a [&'a str]>,
    pub links: Links,
    /// The most bytes one file may have, and the most all kept files may have together.
    pub file_limit: u64,
    pub total_limit: u64,
    /// The most the decompressed stream may have, kept files or not.
    pub stream_limit: u64,
}

/// Why an archive was not extracted. The text names the kind of problem, never a path's content.
#[derive(Debug, PartialEq, Eq)]
pub struct ArchiveError(pub &'static str);

fn io_error(_: io::Error) -> ArchiveError {
    ArchiveError("the archive could not be read or written")
}

/// The relative path an entry is kept at, or `None` when the entry is not kept.
fn target(path: &Path, rule: &Rule<'_>) -> Result<Option<PathBuf>, ArchiveError> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => {}
            _ => return Err(ArchiveError("a path leaves the archive's folder")),
        }
    }
    if rule.strip_first && !parts.is_empty() {
        parts.remove(0);
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let relative: PathBuf = parts.iter().collect();
    if host_os() == HostOs::Windows && !valid_windows_archive_path(&relative) {
        return Err(ArchiveError("a path uses an unsupported Windows name"));
    }
    if let Some(only) = rule.only {
        let text = relative.to_string_lossy().replace('\\', "/");
        if !only.contains(&text.as_str()) {
            return Ok(None);
        }
    }
    Ok(Some(relative))
}

pub(crate) fn valid_windows_archive_path(path: &Path) -> bool {
    path.components().all(|component| {
        let Some(name) = component.as_os_str().to_str() else {
            return false;
        };
        if name.ends_with(['.', ' '])
            || name
                .chars()
                .any(|ch| ch.is_ascii_control() || ":\\<>|\"?*".contains(ch))
        {
            return false;
        }
        let stem = name
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) && !stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
    })
}

/// Writes the files of `archive` below `dest` (which exists and is empty) and returns the paths it
/// wrote, relative to `dest`.
pub fn extract_tgz(
    archive: &[u8],
    dest: &Path,
    rule: &Rule<'_>,
) -> Result<Vec<PathBuf>, ArchiveError> {
    extract(flate2::read::GzDecoder::new(archive), dest, rule).map(|(written, _)| written)
}

pub(crate) fn extract_tgz_stream(
    archive: impl Read,
    dest: &Path,
    rule: &Rule<'_>,
) -> Result<(), ArchiveError> {
    extract_tar_stream(flate2::read::MultiGzDecoder::new(archive), dest, rule)
}

pub(crate) fn extract_tar_stream(
    decoder: impl Read,
    dest: &Path,
    rule: &Rule<'_>,
) -> Result<(), ArchiveError> {
    let (_, mut stream) = extract(decoder, dest, rule)?;
    // Tar stops at its end marker. Drain the decoder and apply the limit
    // to padding as well as entries.
    io::copy(&mut stream, &mut io::sink()).map_err(io_error)?;
    if stream.limit() == 0 {
        return Err(ArchiveError("the archive unpacks to more than the limit"));
    }
    Ok(())
}

fn extract<R: Read>(
    decoder: R,
    dest: &Path,
    rule: &Rule<'_>,
) -> Result<(Vec<PathBuf>, io::Take<R>), ArchiveError> {
    let decoder = decoder.take(rule.stream_limit.saturating_add(1));
    let mut tar = tar::Archive::new(decoder);
    let mut written = Vec::new();
    let mut total = 0u64;
    let mut links = Vec::new();
    for entry in tar
        .entries()
        .map_err(|_| ArchiveError("the archive is not a readable tar.gz"))?
    {
        let mut entry = entry.map_err(|_| ArchiveError("the archive is not a readable tar.gz"))?;
        let kind = entry.header().entry_type();
        match kind {
            EntryType::XGlobalHeader => continue,
            EntryType::Symlink | EntryType::Link => {
                match rule.links {
                    Links::Refuse => return Err(ArchiveError("the archive holds a link")),
                    Links::Skip => {}
                    Links::WithinArchive => {
                        let path = entry.path().map_err(io_error)?;
                        let Some(path) = target(&path, rule)? else {
                            continue;
                        };
                        let to = entry
                            .link_name()
                            .map_err(io_error)?
                            .ok_or(ArchiveError("an archive link has no target"))?
                            .into_owned();
                        links.push((path, to, kind == EntryType::Symlink));
                    }
                }
                continue;
            }
            EntryType::Regular | EntryType::Continuous | EntryType::Directory => {}
            _ => return Err(ArchiveError("the archive holds a special file")),
        }
        let path = entry
            .path()
            .map_err(|_| ArchiveError("an entry has no readable path"))?
            .into_owned();
        let Some(relative) = target(&path, rule)? else {
            continue;
        };
        let place = dest.join(&relative);
        if kind == EntryType::Directory {
            fs::create_dir_all(&place).map_err(io_error)?;
            continue;
        }
        let mode = entry.header().mode().unwrap_or(0);
        if let Some(parent) = place.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&place)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    ArchiveError("an entry names a path twice")
                } else {
                    ArchiveError("cannot create the extracted file")
                }
            })?;
        let mut copied = 0u64;
        let mut block = vec![0u8; 1 << 16];
        loop {
            let read = entry.read(&mut block).map_err(|_| {
                ArchiveError("the archive is cut off, damaged or larger than the limit")
            })?;
            if read == 0 {
                break;
            }
            copied += read as u64;
            total += read as u64;
            if copied > rule.file_limit || total > rule.total_limit {
                return Err(ArchiveError(
                    "a file or the archive is larger than the limit",
                ));
            }
            file.write_all(&block[..read]).map_err(io_error)?;
        }
        drop(file);
        if mode & 0o111 != 0 {
            // Owner-only read, write and run: the way ADE keeps an executable of its own.
            ade_platform::restrict_to_owner(&place).map_err(io_error)?;
        }
        written.push(relative);
    }
    // A stream that ended at the limit was cut by it, not finished.
    let stream = tar.into_inner();
    if stream.limit() == 0 {
        return Err(ArchiveError("the archive unpacks to more than the limit"));
    }
    write_links(dest, links, rule)?;
    Ok((written, stream))
}

fn write_links(
    dest: &Path,
    links: Vec<(PathBuf, PathBuf, bool)>,
    rule: &Rule<'_>,
) -> Result<(), ArchiveError> {
    // Materialize the names as hard links to regular files. No entry is ever
    // extracted or looked up through a symbolic link.
    let mut targets = HashMap::new();
    for (path, to, symbolic) in links {
        let source = if symbolic {
            let mut source = path.parent().expect("archive-relative path").to_path_buf();
            for part in to.components() {
                match part {
                    Component::Normal(part) => source.push(part),
                    Component::CurDir => {}
                    Component::ParentDir if source.pop() => {}
                    _ => return Err(ArchiveError("an archive link leaves the archive")),
                }
            }
            source
        } else {
            target(&to, rule)?.ok_or(ArchiveError("an archive link has no target"))?
        };
        if targets.insert(path, source).is_some() {
            return Err(ArchiveError("an entry names a path twice"));
        }
    }
    for (path, target) in &targets {
        let mut source = target;
        for _ in 0..targets.len() {
            match targets.get(source) {
                Some(next) => source = next,
                None => break,
            }
        }
        if targets.contains_key(source) {
            return Err(ArchiveError("the archive has a link cycle"));
        }
        let source = dest.join(source);
        let metadata = fs::symlink_metadata(&source)
            .map_err(|_| ArchiveError("cannot read the archive link target"))?;
        if !metadata.is_file() {
            return Err(ArchiveError("an archive link needs a regular file"));
        }
        let alias = dest.join(path);
        let parent = alias
            .parent()
            .expect("archive alias has a parent directory");
        fs::create_dir_all(parent)
            .map_err(|_| ArchiveError("cannot create the archive link parent directory"))?;
        fs::hard_link(source, alias)
            .map_err(|_| ArchiveError("cannot materialize the archive link"))?;
    }
    Ok(())
}

mod zip;
pub(crate) use zip::extract_zip;

#[cfg(test)]
mod tests;
