//! Paging over an append-only JSONL file by byte offset (adapters.md 13.2). Offsets
//! are those of line starts; a line without its newline is still being written and
//! is never read. The same engine serves every client.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use super::{ReadError, ReadOptions, Source};
use crate::wire::agents::DialogueItem;

const CHUNK: u64 = 256 * 1024;
/// A record longer than this is skipped, read forward or backward (adapters.md
/// 13.1); the page goes on with the records around it.
const MAX_LINE: u64 = 8 * 1024 * 1024;
/// A page stops after the line that takes its text past this many bytes.
const PAGE_TEXT: usize = 1024 * 1024;

fn open(path: &Path, options: ReadOptions) -> io::Result<File> {
    if options.nofollow {
        ade_platform::open_regular_nofollow(path)
    } else {
        File::open(path)
    }
}

pub(super) struct Page {
    pub items: Vec<DialogueItem>,
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub more: bool,
}

fn weight(items: &[DialogueItem]) -> usize {
    items
        .iter()
        .map(|item| match item {
            DialogueItem::Message { text, .. }
            | DialogueItem::ToolResult { text, .. }
            | DialogueItem::Error { text, .. }
            | DialogueItem::Compaction { text, .. } => text.len(),
            DialogueItem::ToolCall { name, summary, .. } => name.len() + summary.len(),
            DialogueItem::Notice { .. } => 0,
        })
        .sum()
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "dialogue line too long")
}

/// The offset after the last newline at or before `size`, or 0.
fn complete_end(file: &mut File, size: u64, options: ReadOptions) -> io::Result<u64> {
    let mut buffer = vec![0_u8; CHUNK as usize];
    let mut hi = size;
    while hi > 0 {
        options.check()?;
        let lo = hi.saturating_sub(CHUNK);
        let len = usize::try_from(hi - lo).map_err(|_| invalid())?;
        file.seek(SeekFrom::Start(lo))?;
        file.read_exact(&mut buffer[..len])?;
        if let Some(index) = buffer[..len].iter().rposition(|byte| *byte == b'\n') {
            return Ok(lo + index as u64 + 1);
        }
        hi = lo;
    }
    Ok(0)
}

/// One line with its newline: the bytes consumed, and the line when it is within
/// `MAX_LINE`.
fn read_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    options: ReadOptions,
) -> io::Result<(u64, bool)> {
    line.clear();
    let mut consumed = 0_u64;
    let mut kept = true;
    loop {
        options.check()?;
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            break;
        }
        let (take, done) = match buffer.iter().position(|byte| *byte == b'\n') {
            Some(index) => (index + 1, true),
            None => (buffer.len(), false),
        };
        if kept {
            if line.len() as u64 + take as u64 > MAX_LINE {
                kept = false;
                line.clear();
            } else {
                line.extend_from_slice(&buffer[..take]);
            }
        }
        reader.consume(take);
        consumed += take as u64;
        if done {
            break;
        }
    }
    Ok((consumed, kept))
}

/// Whether a line from `from` on yields an item that `wanted` accepts. Only lines with `mark`
/// are decoded, so a long record costs one read. A last line without its end was cut off or is
/// being written, and may be the wanted one wherever it stops: an error, not a no.
pub(super) fn any(
    path: &Path,
    source: &dyn Source,
    from: u64,
    mark: &[u8],
    wanted: impl Fn(&DialogueItem) -> bool,
) -> io::Result<bool> {
    let options = ReadOptions::default();
    let mut file = open(path, options)?;
    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::with_capacity(CHUNK as usize, file);
    let mut line = Vec::new();
    let mut position = from;
    loop {
        let (consumed, kept) = read_line(&mut reader, &mut line, options)?;
        if consumed == 0 {
            return Ok(false);
        }
        if kept
            && line.windows(mark.len()).any(|part| part == mark)
            && source
                .decode_with(&line, position, options)
                .iter()
                .any(&wanted)
        {
            return Ok(true);
        }
        // A row over `MAX_LINE` is dropped, and is longer than any message looked for here.
        if kept && line.last() != Some(&b'\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        position += consumed;
    }
}

/// Hands on every whole line from `from`, until `bytes` were read. Where the next line begins, and
/// whether it may be there already. A file that is shorter now is being written anew, and what was
/// read of it is not read again.
pub(super) fn lines(
    path: &Path,
    from: u64,
    bytes: u64,
    mut each: impl FnMut(&[u8]),
) -> io::Result<(u64, bool)> {
    let options = ReadOptions::default();
    let mut file = open(path, options)?;
    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::with_capacity(CHUNK as usize, file);
    let mut line = Vec::new();
    let mut position = from;
    while position - from < bytes {
        let (consumed, kept) = read_line(&mut reader, &mut line, options)?;
        if consumed == 0 || kept && line.last() != Some(&b'\n') {
            return Ok((position, false));
        }
        if kept {
            each(&line);
        }
        position += consumed;
    }
    Ok((position, true))
}

/// Lines from `from` on, oldest first: the follow direction.
#[cfg(test)]
pub(super) fn after(
    path: &Path,
    source: &dyn Source,
    from: u64,
    limit: usize,
) -> Result<Page, ReadError> {
    after_with(path, source, from, limit, ReadOptions::default())
}

pub(super) fn after_with(
    path: &Path,
    source: &dyn Source,
    from: u64,
    limit: usize,
    options: ReadOptions,
) -> Result<Page, ReadError> {
    let mut file = open(path, options)?;
    let size = file.metadata()?.len();
    if from > size {
        return Err(ReadError::Expired);
    }
    let complete = complete_end(&mut file, size, options)?;
    let mut items = Vec::new();
    let mut text = 0;
    let mut position = from;
    if from < complete {
        file.seek(SeekFrom::Start(from))?;
        let mut reader = BufReader::new(file.take(complete - from));
        let mut line = Vec::new();
        while position < complete && items.len() < limit && text < PAGE_TEXT {
            let (consumed, kept) = read_line(&mut reader, &mut line, options)?;
            if consumed == 0 {
                break;
            }
            if kept {
                let decoded = source.decode_with(&line, position, options);
                text += weight(&decoded);
                items.extend(decoded);
            }
            position += consumed;
        }
    }
    Ok(Page {
        items,
        start: from,
        end: position,
        size,
        more: position < complete,
    })
}

/// The newest lines that end at or before `before` (the end of the complete lines
/// when absent), oldest first: the paging direction.
#[cfg(test)]
pub(super) fn before(
    path: &Path,
    source: &dyn Source,
    before: Option<u64>,
    limit: usize,
) -> Result<Page, ReadError> {
    before_with(path, source, before, limit, ReadOptions::default())
}

pub(super) fn before_with(
    path: &Path,
    source: &dyn Source,
    before: Option<u64>,
    limit: usize,
    options: ReadOptions,
) -> Result<Page, ReadError> {
    let mut file = open(path, options)?;
    let size = file.metadata()?.len();
    let complete = complete_end(&mut file, size, options)?;
    let hi = match before {
        Some(offset) if offset > size => return Err(ReadError::Expired),
        Some(offset) => offset.min(complete),
        None => complete,
    };
    let mut collected: Vec<Vec<DialogueItem>> = Vec::new();
    let mut count = 0;
    let mut text = 0;
    // `head` holds [lo, from): bytes read and not yet taken as lines. It ends right
    // after a newline, and `from` is the start of the oldest line taken.
    let mut from = hi;
    let mut lo = hi;
    let mut head: Vec<u8> = Vec::new();
    let mut buffer = vec![0_u8; CHUNK as usize];
    'lines: while from > 0 && count < limit && text < PAGE_TEXT {
        options.check()?;
        while !head.is_empty() {
            let body = &head[..head.len() - 1];
            let index = match body.iter().rposition(|byte| *byte == b'\n') {
                Some(index) => index + 1,
                None if lo == 0 => 0,
                None => break,
            };
            let start = lo + index as u64;
            let decoded = if (head.len() - index) as u64 > MAX_LINE {
                Vec::new()
            } else {
                source.decode_with(&head[index..], start, options)
            };
            head.truncate(index);
            from = start;
            if !decoded.is_empty() {
                count += decoded.len();
                text += weight(&decoded);
                collected.push(decoded);
            }
            if count >= limit || text >= PAGE_TEXT || from == 0 {
                break 'lines;
            }
        }
        if lo == 0 {
            break;
        }
        // Read the chunk before `lo`. `head` is the line being read, its start not
        // found yet. A line longer than `MAX_LINE` is skipped, and is never held
        // past that bound: the check is made on the chunk before it is added.
        let next = lo.saturating_sub(CHUNK);
        let len = usize::try_from(lo - next).map_err(|_| invalid())?;
        file.seek(SeekFrom::Start(next))?;
        file.read_exact(&mut buffer[..len])?;
        lo = next;
        let mut newline = buffer[..len].iter().rposition(|byte| *byte == b'\n');
        let line = head.len() as u64 + newline.map_or(len as u64, |index| (len - index - 1) as u64);
        if line > MAX_LINE {
            // Drop what was read of it and read on, back to the newline that ends
            // the line before it, keeping none of the bytes in between.
            head.clear();
            let mut start = None;
            loop {
                options.check()?;
                if let Some(index) = newline {
                    head.extend_from_slice(&buffer[..=index]);
                    start = Some(lo + index as u64 + 1);
                    break;
                }
                if lo == 0 {
                    break;
                }
                let next = lo.saturating_sub(CHUNK);
                let len = usize::try_from(lo - next).map_err(|_| invalid())?;
                file.seek(SeekFrom::Start(next))?;
                file.read_exact(&mut buffer[..len])?;
                lo = next;
                newline = buffer[..len].iter().rposition(|byte| *byte == b'\n');
            }
            from = start.unwrap_or(0);
            if from == 0 {
                break;
            }
            continue;
        }
        head.splice(0..0, buffer[..len].iter().copied());
    }
    Ok(Page {
        items: collected.into_iter().rev().flatten().collect(),
        start: from,
        end: hi,
        size,
        more: hi < complete,
    })
}
