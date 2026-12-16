//! Bounded zip extraction with the tar reader's rules: plain files and folders only, no path out
//! of the destination, every file created new, links skipped, refused or resolved within the
//! archive, and the caller's limits applied before any byte is written.
//!
//! A small reader of its own instead of a crate: one central directory, stored or deflated
//! entries, no zip64, no encryption, no multi-disk archives. Every entry's local header must agree
//! with its central record, its data must lie before the central directory, and no two entries may
//! share bytes, so one archive has exactly one reading.
//!
//! The names are checked as Windows and macOS compare them before anything is written: two names
//! that differ only in case would land in one place there, implicit parent folders included.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use ade_platform::portable::names::WINDOWS_DEVICE_NAMES;

use super::{ArchiveError, Links, Rule, target, write_links};

const END_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const END_SIZE: usize = 22;
const CENTRAL_SIZE: usize = 46;
const LOCAL_SIZE: u64 = 30;
const MAX_COMMENT: usize = 0xffff;
/// The most central-directory bytes read into memory.
const CENTRAL_LIMIT: u64 = 32 << 20;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;
/// Encrypted, strongly encrypted, or with masked local headers.
const ENCRYPTION_FLAGS: u16 = 1 | (1 << 6) | (1 << 13);
const DESCRIPTOR_FLAG: u16 = 1 << 3;
const UTF8_FLAG: u16 = 1 << 11;
/// `version made by`'s high byte for Unix, whose external attributes carry `st_mode`.
const MADE_BY_UNIX: u8 = 3;
const MODE_TYPE: u32 = 0o170_000;
const MODE_FILE: u32 = 0o100_000;
const MODE_DIR: u32 = 0o040_000;
const MODE_LINK: u32 = 0o120_000;
const DOS_DIRECTORY: u32 = 0x10;

fn bad(reason: &'static str) -> ArchiveError {
    ArchiveError(reason)
}

fn unreadable(_: io::Error) -> ArchiveError {
    bad("the archive is not a readable zip")
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

enum Kind {
    File { executable: bool },
    Directory,
    Link,
}

struct Entry {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
    kind: Kind,
}

/// One path component the archive may name on every OS: not empty, not `.` or `..`, no character
/// Windows forbids or treats specially, no trailing dot or space, no device name.
fn component_ok(part: &str) -> bool {
    if part.is_empty() || part == "." || part == ".." || part.ends_with(['.', ' ']) {
        return false;
    }
    if part
        .chars()
        .any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let stem = part.split('.').next().unwrap_or(part).to_ascii_lowercase();
    !WINDOWS_DEVICE_NAMES.contains(&stem.trim_end())
}

/// A component as a case-insensitive file system compares it. Windows upcases each character and
/// macOS folds case; folding through both refuses whatever either would treat as one name.
fn folded(part: &str) -> String {
    // A character whose mapping is longer than one keeps itself, as a file system's table does.
    fn one(mut mapped: impl ExactSizeIterator<Item = char>, c: char) -> char {
        if mapped.len() == 1 {
            mapped.next().unwrap_or(c)
        } else {
            c
        }
    }
    part.chars()
        .map(|c| {
            let lower = one(c.to_lowercase(), c);
            one(lower.to_uppercase(), lower)
        })
        .collect()
}

/// Every place an archive writes, keyed as a case-insensitive file system sees it, with the
/// spelling that first named it and whether it is a folder.
#[derive(Default)]
struct Places(HashMap<Vec<String>, (PathBuf, bool)>);

impl Places {
    /// Adds `relative` and each folder above it, refusing a second spelling of a place, a place
    /// that is both a file and a folder, and a file named twice.
    fn add(&mut self, relative: &Path, folder: bool) -> Result<(), ArchiveError> {
        let parts: Vec<&str> = relative
            .iter()
            .map(|part| part.to_str().expect("archive names are UTF-8"))
            .collect();
        let mut key = Vec::with_capacity(parts.len());
        let mut spelled = PathBuf::new();
        for (index, part) in parts.iter().enumerate() {
            key.push(folded(part));
            spelled.push(part);
            let is_folder = folder || index + 1 < parts.len();
            match self.0.get(&key) {
                None => {
                    self.0.insert(key.clone(), (spelled.clone(), is_folder));
                }
                Some((first, _)) if *first != spelled => {
                    return Err(bad("two names differ only in case"));
                }
                Some((_, was_folder)) if *was_folder != is_folder => {
                    return Err(bad("a name is both a file and a folder"));
                }
                Some(_) if !is_folder => return Err(bad("an entry names a path twice")),
                Some(_) => {}
            }
        }
        Ok(())
    }
}

/// The archive's name as a relative path, and whether it names a folder.
fn entry_path(name: &str) -> Result<(PathBuf, bool), ArchiveError> {
    let (body, folder) = match name.strip_suffix('/') {
        Some(body) => (body, true),
        None => (name, false),
    };
    if body.is_empty() || !body.split('/').all(component_ok) {
        return Err(bad("an entry's name is not a plain relative path"));
    }
    Ok((body.split('/').collect(), folder))
}

fn kind(made_by: u16, external: u32, folder: bool) -> Result<Kind, ArchiveError> {
    let unix = (made_by >> 8) as u8 == MADE_BY_UNIX;
    let mode = external >> 16;
    if unix && mode & MODE_TYPE != 0 {
        return match mode & MODE_TYPE {
            MODE_LINK if !folder => Ok(Kind::Link),
            MODE_DIR if folder => Ok(Kind::Directory),
            MODE_FILE if !folder => Ok(Kind::File {
                executable: mode & 0o111 != 0,
            }),
            MODE_DIR | MODE_FILE | MODE_LINK => Err(bad("an entry's name and type disagree")),
            _ => Err(bad("the archive holds a special file")),
        };
    }
    if folder || (!unix && external & DOS_DIRECTORY != 0) {
        if !folder {
            return Err(bad("an entry's name and type disagree"));
        }
        return Ok(Kind::Directory);
    }
    Ok(Kind::File { executable: false })
}

/// The end record: where the central directory is, and how many entries it has.
fn end_record<R: Read + Seek>(archive: &mut R) -> Result<(u64, u64, usize), ArchiveError> {
    let len = archive.seek(SeekFrom::End(0)).map_err(unreadable)?;
    let tail_len = len.min((END_SIZE + MAX_COMMENT) as u64);
    if tail_len < END_SIZE as u64 {
        return Err(bad("the archive is not a readable zip"));
    }
    archive
        .seek(SeekFrom::Start(len - tail_len))
        .map_err(unreadable)?;
    let mut tail = vec![0u8; tail_len as usize];
    archive.read_exact(&mut tail).map_err(unreadable)?;
    // The record whose comment ends exactly at the end of the file.
    let at = (0..=tail.len() - END_SIZE)
        .rev()
        .find(|&at| {
            u32_at(&tail, at) == END_SIGNATURE
                && at + END_SIZE + usize::from(u16_at(&tail, at + 20)) == tail.len()
        })
        .ok_or(bad("the archive is not a readable zip"))?;
    let record = &tail[at..];
    let (disk, central_disk) = (u16_at(record, 4), u16_at(record, 6));
    let (on_disk, entries) = (u16_at(record, 8), u16_at(record, 10));
    let (size, offset) = (u32_at(record, 12), u32_at(record, 16));
    if at >= 20 && u32_at(&tail, at - 20) == ZIP64_LOCATOR_SIGNATURE
        || entries == u16::MAX
        || size == u32::MAX
        || offset == u32::MAX
    {
        return Err(bad("zip64 archives are not supported"));
    }
    if disk != 0 || central_disk != 0 || on_disk != entries {
        return Err(bad("multi-part zip archives are not supported"));
    }
    let end_at = len - tail_len + at as u64;
    let (size, offset) = (u64::from(size), u64::from(offset));
    // Nothing between the central directory and the end record, and nothing before the first
    // entry the archive does not account for.
    if offset + size != end_at {
        return Err(bad(
            "the archive's directory is not where its end record says",
        ));
    }
    if size > CENTRAL_LIMIT {
        return Err(bad("the archive's directory is larger than the limit"));
    }
    Ok((offset, size, usize::from(entries)))
}

fn central_directory<R: Read + Seek>(archive: &mut R) -> Result<(Vec<Entry>, u64), ArchiveError> {
    let (offset, size, count) = end_record(archive)?;
    archive.seek(SeekFrom::Start(offset)).map_err(unreadable)?;
    let mut directory = vec![0u8; size as usize];
    archive.read_exact(&mut directory).map_err(unreadable)?;
    let mut entries = Vec::with_capacity(count);
    let mut at = 0usize;
    while at < directory.len() {
        let header = directory
            .get(at..at + CENTRAL_SIZE)
            .ok_or(bad("the archive's directory is damaged"))?;
        if u32_at(header, 0) != CENTRAL_SIGNATURE {
            return Err(bad("the archive's directory is damaged"));
        }
        let made_by = u16_at(header, 4);
        let flags = u16_at(header, 8);
        let method = u16_at(header, 10);
        let crc = u32_at(header, 16);
        let compressed = u32_at(header, 20);
        let size = u32_at(header, 24);
        let name_len = usize::from(u16_at(header, 28));
        let extra_len = usize::from(u16_at(header, 30));
        let comment_len = usize::from(u16_at(header, 32));
        let start_disk = u16_at(header, 34);
        let external = u32_at(header, 38);
        let local = u32_at(header, 42);
        let name_at = at + CENTRAL_SIZE;
        let name = directory
            .get(name_at..name_at + name_len)
            .ok_or(bad("the archive's directory is damaged"))?;
        at = name_at + name_len + extra_len + comment_len;
        if at > directory.len() {
            return Err(bad("the archive's directory is damaged"));
        }
        if flags & ENCRYPTION_FLAGS != 0 {
            return Err(bad("the archive is encrypted"));
        }
        if !matches!(method, STORED | DEFLATED) {
            return Err(bad("an entry uses an unsupported compression method"));
        }
        if compressed == u32::MAX || size == u32::MAX || local == u32::MAX || start_disk != 0 {
            return Err(bad("zip64 archives are not supported"));
        }
        if method == STORED && compressed != size {
            return Err(bad("a stored entry's sizes disagree"));
        }
        if flags & UTF8_FLAG == 0 && !name.is_ascii() {
            return Err(bad("an entry's name is not UTF-8"));
        }
        let name = std::str::from_utf8(name)
            .map_err(|_| bad("an entry's name is not UTF-8"))?
            .to_owned();
        let (_, folder) = entry_path(&name)?;
        entries.push(Entry {
            kind: kind(made_by, external, folder)?,
            name,
            flags,
            method,
            crc,
            compressed: u64::from(compressed),
            size: u64::from(size),
            offset: u64::from(local),
        });
    }
    if entries.len() != count {
        return Err(bad("the archive's directory is damaged"));
    }
    Ok((entries, offset))
}

/// Reads an entry's local header, checks it against the central record, and returns where its
/// data starts.
fn data_start<R: Read + Seek>(archive: &mut R, entry: &Entry) -> Result<u64, ArchiveError> {
    archive
        .seek(SeekFrom::Start(entry.offset))
        .map_err(unreadable)?;
    let mut header = [0u8; LOCAL_SIZE as usize];
    archive.read_exact(&mut header).map_err(unreadable)?;
    let name_len = u16_at(&header, 26);
    let extra_len = u16_at(&header, 28);
    let mut name = vec![0u8; usize::from(name_len)];
    archive.read_exact(&mut name).map_err(unreadable)?;
    let flags = u16_at(&header, 6);
    let described = flags & DESCRIPTOR_FLAG != 0;
    let agrees = u32_at(&header, 0) == LOCAL_SIGNATURE
        && flags & ENCRYPTION_FLAGS == 0
        && u16_at(&header, 8) == entry.method
        && name == entry.name.as_bytes()
        && (described
            || (u32_at(&header, 14) == entry.crc
                && u64::from(u32_at(&header, 18)) == entry.compressed
                && u64::from(u32_at(&header, 22)) == entry.size));
    if !agrees || described != (entry.flags & DESCRIPTOR_FLAG != 0) {
        return Err(bad("an entry's local header disagrees with the directory"));
    }
    Ok(entry.offset + LOCAL_SIZE + u64::from(name_len) + u64::from(extra_len))
}

/// Streams one entry's bytes to `sink`, checking the declared size and the CRC-32.
fn copy_entry<R: Read + Seek>(
    archive: &mut R,
    entry: &Entry,
    start: u64,
    sink: &mut impl Write,
) -> Result<(), ArchiveError> {
    archive.seek(SeekFrom::Start(start)).map_err(unreadable)?;
    let raw = (&mut *archive).take(entry.compressed);
    let mut reader: Box<dyn Read + '_> = if entry.method == DEFLATED {
        Box::new(flate2::read::DeflateDecoder::new(raw))
    } else {
        Box::new(raw)
    };
    let mut reader = (&mut reader).take(entry.size.saturating_add(1));
    let mut crc = flate2::Crc::new();
    let mut copied = 0u64;
    let mut block = vec![0u8; 1 << 16];
    loop {
        let read = reader
            .read(&mut block)
            .map_err(|_| bad("the archive is cut off, damaged or larger than the limit"))?;
        if read == 0 {
            break;
        }
        copied += read as u64;
        if copied > entry.size {
            return Err(bad("an entry unpacks to more than it declares"));
        }
        crc.update(&block[..read]);
        sink.write_all(&block[..read])
            .map_err(|_| bad("the archive could not be read or written"))?;
    }
    if copied != entry.size {
        return Err(bad("an entry unpacks to less than it declares"));
    }
    if crc.sum() != entry.crc {
        return Err(bad("an entry's checksum does not match"));
    }
    Ok(())
}

/// Writes the files of the zip `archive` below `dest` (which exists and is empty).
pub(crate) fn extract_zip<R: Read + Seek>(
    mut archive: R,
    dest: &Path,
    rule: &Rule<'_>,
) -> Result<(), ArchiveError> {
    let (entries, central) = central_directory(&mut archive)?;
    let declared = entries.iter().map(|entry| entry.size).sum::<u64>();
    if declared > rule.stream_limit {
        return Err(bad("the archive unpacks to more than the limit"));
    }
    // Each entry's bytes, local header included, lie before the directory and apart from every
    // other entry's.
    let mut spans = Vec::with_capacity(entries.len());
    for entry in &entries {
        let start = data_start(&mut archive, entry)?;
        let end = start
            .checked_add(entry.compressed)
            .filter(|&end| end <= central)
            .ok_or(bad("an entry's data runs past the archive's directory"))?;
        spans.push((entry.offset, end, start));
    }
    let mut sorted: Vec<(u64, u64)> = spans.iter().map(|&(from, to, _)| (from, to)).collect();
    sorted.sort_unstable();
    if sorted.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return Err(bad("two entries share bytes"));
    }
    // Every name the archive keeps, links resolved within it included, stays apart from the others
    // on a case-insensitive file system. Refused and skipped links write nothing.
    let mut places = Places::default();
    for entry in &entries {
        if matches!(entry.kind, Kind::Link) && !matches!(rule.links, Links::WithinArchive) {
            continue;
        }
        let (path, _) = entry_path(&entry.name)?;
        if let Some(relative) = target(&path, rule)? {
            places.add(&relative, matches!(entry.kind, Kind::Directory))?;
        }
    }

    let mut total = 0u64;
    let mut links = Vec::new();
    for (entry, &(_, _, start)) in entries.iter().zip(&spans) {
        let (path, _) = entry_path(&entry.name)?;
        if let Kind::Link = entry.kind {
            match rule.links {
                Links::Refuse => return Err(bad("the archive holds a link")),
                Links::Skip => continue,
                Links::WithinArchive => {
                    let Some(path) = target(&path, rule)? else {
                        continue;
                    };
                    if entry.size > 4096 {
                        return Err(bad("an archive link has no target"));
                    }
                    let mut to = Vec::new();
                    copy_entry(&mut archive, entry, start, &mut to)?;
                    let to =
                        String::from_utf8(to).map_err(|_| bad("an archive link has no target"))?;
                    links.push((path, PathBuf::from(to), true));
                    continue;
                }
            }
        }
        let Some(relative) = target(&path, rule)? else {
            continue;
        };
        let place = dest.join(&relative);
        let executable = match entry.kind {
            Kind::Directory => {
                fs::create_dir_all(&place).map_err(super::io_error)?;
                continue;
            }
            Kind::File { executable } => executable,
            Kind::Link => unreachable!("links are handled above"),
        };
        if entry.size > rule.file_limit {
            return Err(bad("a file or the archive is larger than the limit"));
        }
        total += entry.size;
        if total > rule.total_limit {
            return Err(bad("a file or the archive is larger than the limit"));
        }
        if let Some(parent) = place.parent() {
            fs::create_dir_all(parent).map_err(super::io_error)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&place)
            .map_err(|_| bad("an entry names a path twice"))?;
        copy_entry(&mut archive, entry, start, &mut file)?;
        drop(file);
        if executable {
            ade_platform::restrict_to_owner(&place).map_err(super::io_error)?;
        }
    }
    write_links(dest, links, rule)
}

#[cfg(test)]
mod tests;
