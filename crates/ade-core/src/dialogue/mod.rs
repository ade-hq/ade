//! The dialogue view's reader (adapters.md 13): the role's conversation from the
//! agent CLI's own record of the verified session, read on demand from a byte
//! offset. The core's adapter tick already observes the file's length for usage and
//! publishes `terminal.dialogue_updated` when it grows (`grown`); nothing here
//! tails a file. A client plugs in by implementing `Source`.

mod claude;
mod codex;
mod page;

use std::{io, path::PathBuf};

use serde_json::Value;

use crate::{
    claude::Generation,
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterVerification, DialogueItem, DialogueReadArgs, DialogueReadResult,
        DialogueState, DialogueUnavailable,
    },
};

/// Characters kept of one message, one tool result and one error (adapters.md 13.1).
const MESSAGE_CHARS: usize = 8_000;
const RESULT_CHARS: usize = 2_000;
const SUMMARY_CHARS: usize = 160;
/// Items one line yields at most.
const LINE_ITEMS: usize = 32;
const DEFAULT_LIMIT: u32 = 50;

/// Where a verified binding's file is, or why there is none.
pub(crate) enum Located {
    Found(PathBuf),
    Unavailable(DialogueUnavailable),
}

/// One agent CLI's record: where the verified session's file is and what a line of
/// it says.
pub(crate) trait Source: Sync {
    /// The file of the generation's verified session. Called only for a `verified`
    /// binding with an id.
    fn locate(&self, generation: &Generation) -> Located;
    /// The items of one complete line starting at `offset`. A line the reader does
    /// not understand yields none.
    fn decode(&self, line: &[u8], offset: u64) -> Vec<DialogueItem>;
}

pub(crate) fn source(client: AccountClient) -> Option<&'static dyn Source> {
    match client {
        AccountClient::ClaudeCode => Some(&claude::Claude),
        AccountClient::Codex => Some(&codex::Codex),
        AccountClient::QwenCode | AccountClient::Antigravity => None,
    }
}

pub(crate) enum ReadError {
    /// `before` or `after` lies beyond the file: it was replaced or shortened.
    Expired,
    Io(io::Error),
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The file `generation` reads for the dialogue, or the reason there is none.
pub(crate) fn locate(
    generation: &Generation,
) -> (AccountClient, Result<PathBuf, DialogueUnavailable>) {
    let client = generation.binding.client;
    let session = &generation.binding.session;
    let located = match session.verification {
        AdapterVerification::Pending => Err(DialogueUnavailable::SessionPending),
        AdapterVerification::Unverified => Err(DialogueUnavailable::SessionUnverified),
        AdapterVerification::Verified if session.id.is_none() => {
            Err(DialogueUnavailable::SessionPending)
        }
        AdapterVerification::Verified => match source(client) {
            None => Err(DialogueUnavailable::UnsupportedClient),
            Some(source) => match source.locate(generation) {
                Located::Found(path) => Ok(path),
                Located::Unavailable(reason) => Err(reason),
            },
        },
    };
    (client, located)
}

/// Answer `dialogue.read` for a generation whose adapter state the store holds.
pub(crate) fn read(
    generation: &Generation,
    args: &DialogueReadArgs,
) -> Result<DialogueReadResult, ReadError> {
    let (client, located) = locate(generation);
    let path = match located {
        Ok(path) => path,
        Err(reason) => return Ok(DialogueReadResult::unavailable(client, reason)),
    };
    let source = source(client).ok_or_else(|| io::Error::other("no reader"))?;
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, 200) as usize;
    let page = match args.after {
        Some(after) => page::after(&path, source, after, limit),
        None => page::before(&path, source, args.before, limit),
    };
    let page = match page {
        Ok(page) => page,
        Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DialogueReadResult::unavailable(
                client,
                DialogueUnavailable::FileMissing,
            ));
        }
        Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::InvalidData => {
            return Ok(DialogueReadResult::unavailable(
                client,
                DialogueUnavailable::FileUnreadable,
            ));
        }
        Err(error) => return Err(error),
    };
    Ok(DialogueReadResult {
        state: DialogueState::Available,
        client,
        reason: None,
        session_id: generation.binding.session.id.clone(),
        generation: Some(generation.generation),
        items: Some(page.items),
        start: Some(page.start),
        end: Some(page.end),
        size: Some(page.size),
        older: Some(page.start > 0),
        more: Some(page.more),
    })
}

/// The length of the generation's main session file as the adapter tick last
/// observed it for usage (7), when it differs from `before`'s: the size
/// `terminal.dialogue_updated` carries. It reads no file: the tick already did.
pub(crate) fn grown(before: &Generation, after: &Generation) -> Option<u64> {
    let size = observed(after)?;
    (observed(before) != Some(size)).then_some(size)
}

fn observed(generation: &Generation) -> Option<u64> {
    generation
        .usage_ends
        .iter()
        .find(|(path, _)| crate::claude::Transcript::session_path(path).as_deref() == Some(path))
        .map(|(_, end)| *end)
}

// What the readers share.

/// At most `limit` characters of `text`, and whether it was cut.
pub(super) fn clip(text: &str, limit: usize) -> (String, bool) {
    match text.char_indices().nth(limit) {
        Some((end, _)) => (text[..end].to_owned(), true),
        None => (text.to_owned(), false),
    }
}

/// The text on one line, cut at `SUMMARY_CHARS`.
pub(super) fn summarize(text: &str) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        if line.chars().count() > SUMMARY_CHARS {
            break;
        }
    }
    clip(&line, SUMMARY_CHARS).0
}

/// A record's own time in the wire's form, if it has a valid one.
pub(super) fn at(value: &Value) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|date| timestamp(date.timestamp_millis()))
}

/// Builds one line's items with their `offset` and index.
pub(super) struct Items {
    offset: u64,
    at: Option<String>,
    items: Vec<DialogueItem>,
}

impl Items {
    pub(super) fn new(offset: u64, at: Option<String>) -> Self {
        Self {
            offset,
            at,
            items: Vec::new(),
        }
    }

    fn next(&mut self) -> Option<(u64, u32, Option<String>)> {
        (self.items.len() < LINE_ITEMS).then(|| {
            (
                self.offset,
                u32::try_from(self.items.len()).unwrap_or(0),
                self.at.clone(),
            )
        })
    }

    pub(super) fn message(&mut self, role: crate::wire::agents::DialogueRole, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if let Some((offset, n, at)) = self.next() {
            let (text, truncated) = clip(text, MESSAGE_CHARS);
            self.items.push(DialogueItem::Message {
                offset,
                n,
                at,
                role,
                text,
                truncated,
            });
        }
    }

    pub(super) fn tool_call(&mut self, call_id: &str, name: &str, summary: &str) {
        if let Some((offset, n, at)) = self.next() {
            self.items.push(DialogueItem::ToolCall {
                offset,
                n,
                at,
                call_id: clip(call_id, 128).0,
                name: clip(if name.is_empty() { "tool" } else { name }, 128).0,
                summary: summarize(summary),
            });
        }
    }

    pub(super) fn tool_result(&mut self, call_id: &str, text: &str, is_error: bool) {
        if let Some((offset, n, at)) = self.next() {
            let (text, truncated) = clip(text, RESULT_CHARS);
            self.items.push(DialogueItem::ToolResult {
                offset,
                n,
                at,
                call_id: clip(call_id, 128).0,
                text,
                truncated,
                is_error,
            });
        }
    }

    pub(super) fn error(&mut self, text: &str) {
        if let Some((offset, n, at)) = self.next() {
            self.items.push(DialogueItem::Error {
                offset,
                n,
                at,
                text: clip(text.trim(), RESULT_CHARS).0,
            });
        }
    }

    pub(super) fn finish(self) -> Vec<DialogueItem> {
        self.items
    }
}

#[cfg(test)]
mod tests;
