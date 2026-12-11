//! Paging over an append-only JSONL file by byte offset (adapters.md 13.2). Offsets
//! are those of line starts; a line without its newline is still being written and
//! is never read. The same engine serves every client.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use super::{ReadError, Source};
use crate::wire::agents::DialogueItem;

const CHUNK: u64 = 256 * 1024;
/// A record longer than this is skipped, read forward or backward (adapters.md
/// 13.1); the page goes on with the records around it.
const MAX_LINE: u64 = 8 * 1024 * 1024;
/// A page stops after the line that takes its text past this many bytes.
const PAGE_TEXT: usize = 1024 * 1024;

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
            | DialogueItem::Error { text, .. } => text.len(),
            DialogueItem::ToolCall { name, summary, .. } => name.len() + summary.len(),
        })
        .sum()
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "dialogue line too long")
}

/// The offset after the last newline at or before `size`, or 0.
fn complete_end(file: &mut File, size: u64) -> io::Result<u64> {
    let mut buffer = vec![0_u8; CHUNK as usize];
    let mut hi = size;
    while hi > 0 {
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
fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<(u64, bool)> {
    line.clear();
    let mut consumed = 0_u64;
    let mut kept = true;
    loop {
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

/// Lines from `from` on, oldest first: the follow direction.
pub(super) fn after(
    path: &Path,
    source: &dyn Source,
    from: u64,
    limit: usize,
) -> Result<Page, ReadError> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if from > size {
        return Err(ReadError::Expired);
    }
    let complete = complete_end(&mut file, size)?;
    let mut items = Vec::new();
    let mut text = 0;
    let mut position = from;
    if from < complete {
        file.seek(SeekFrom::Start(from))?;
        let mut reader = BufReader::new(file.take(complete - from));
        let mut line = Vec::new();
        while position < complete && items.len() < limit && text < PAGE_TEXT {
            let (consumed, kept) = read_line(&mut reader, &mut line)?;
            if consumed == 0 {
                break;
            }
            if kept {
                let decoded = source.decode(&line, position);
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
pub(super) fn before(
    path: &Path,
    source: &dyn Source,
    before: Option<u64>,
    limit: usize,
) -> Result<Page, ReadError> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let complete = complete_end(&mut file, size)?;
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
                source.decode(&head[index..], start)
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
        if head.len() as u64 > MAX_LINE {
            // The line being read is longer than a record may be: drop what was
            // read of it and read on, back to the newline that ends the line
            // before it, keeping none of the bytes in between.
            head.clear();
            let mut start = None;
            while lo > 0 && start.is_none() {
                let next = lo.saturating_sub(CHUNK);
                let len = usize::try_from(lo - next).map_err(|_| invalid())?;
                file.seek(SeekFrom::Start(next))?;
                file.read_exact(&mut buffer[..len])?;
                lo = next;
                if let Some(index) = buffer[..len].iter().rposition(|byte| *byte == b'\n') {
                    head.extend_from_slice(&buffer[..=index]);
                    start = Some(lo + index as u64 + 1);
                }
            }
            from = start.unwrap_or(0);
            if from == 0 {
                break;
            }
            continue;
        }
        let next = lo.saturating_sub(CHUNK);
        let len = usize::try_from(lo - next).map_err(|_| invalid())?;
        file.seek(SeekFrom::Start(next))?;
        file.read_exact(&mut buffer[..len])?;
        let mut joined = Vec::with_capacity(len + head.len());
        joined.extend_from_slice(&buffer[..len]);
        joined.extend_from_slice(&head);
        head = joined;
        lo = next;
    }
    Ok(Page {
        items: collected.into_iter().rev().flatten().collect(),
        start: from,
        end: hi,
        size,
        more: hi < complete,
    })
}
