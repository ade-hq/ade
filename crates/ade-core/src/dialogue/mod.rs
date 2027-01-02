//! The dialogue view's reader (adapters.md 13): the role's conversation from the
//! agent CLI's own record of the verified session, read on demand from a byte
//! offset. The core's adapter tick keeps a `Watch` of the located file's length and
//! publishes `terminal.dialogue_updated` when it grows. The same tick reads the new
//! lines once for the calls that the warnings count (`calls`).
//! A client plugs in by implementing `Source`.

mod antigravity;
pub(crate) mod calls;
mod claude;
pub(crate) mod codex;
mod page;
mod qwen;
pub(crate) mod speech;

use std::{collections::BTreeMap, io, ops::Range, path::PathBuf, time::Instant};

use serde_json::Value;

use crate::{
    claude::Generation,
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterSessionMode, AdapterVerification, DialogueItem, DialogueNotice,
        DialoguePaste, DialogueReadArgs, DialogueReadResult, DialogueRole, DialogueSender,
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

/// Use the same verified transcript path as the usage reader.
fn locate_transcript(generation: &Generation) -> Located {
    match generation.transcript() {
        Ok(Some(transcript)) => Located::Found(transcript.path),
        Ok(None) => Located::Unavailable(DialogueUnavailable::FileMissing),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Located::Unavailable(DialogueUnavailable::FileMissing)
        }
        Err(_) => Located::Unavailable(DialogueUnavailable::FileUnreadable),
    }
}

/// One agent CLI's record: where the verified session's file is and what a line of
/// it says.
pub(crate) trait Source: Sync {
    /// The file of the generation's verified session. Called only for a `verified`
    /// binding with an id.
    fn locate(&self, generation: &Generation) -> Located;
    /// The items of one complete line starting at `offset`. A line the reader does
    /// not understand yields none.
    fn decode_with(&self, line: &[u8], offset: u64, options: ReadOptions) -> Vec<DialogueItem>;

    #[cfg(test)]
    fn decode(&self, line: &[u8], offset: u64) -> Vec<DialogueItem> {
        self.decode_with(line, offset, ReadOptions::default())
    }
}

/// Who sent a user message that the person did not write, by the record's own id.
pub(crate) type Senders = BTreeMap<String, DialogueSender>;

#[derive(Clone, Copy, Default)]
pub(crate) struct ReadOptions<'a> {
    pub senders: Option<&'a Senders>,
    pub filter: Option<fn(&str) -> String>,
    pub message_chars: Option<usize>,
    pub deadline: Option<Instant>,
    pub nofollow: bool,
    /// Read a paste without the client's wrapper, as the dialogue shows it. Every other reader
    /// of the record keeps the text as written.
    pub unwrap_pastes: bool,
}

impl ReadOptions<'_> {
    fn check(self) -> io::Result<()> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        Ok(())
    }

    fn text(self, text: &str) -> std::borrow::Cow<'_, str> {
        self.filter
            .map_or_else(|| text.into(), |filter| filter(text).into())
    }
}

fn source(client: AccountClient) -> Option<&'static dyn Source> {
    Some(match client {
        AccountClient::ClaudeCode => &claude::Claude,
        AccountClient::Codex => &codex::Codex,
        AccountClient::QwenCode => &qwen::Qwen,
        AccountClient::Antigravity => &antigravity::Antigravity,
        AccountClient::OpenCode2 => return None,
    })
}

pub enum ReadError {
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
    let Some(source) = source(client) else {
        return (client, Err(DialogueUnavailable::UnsupportedClient));
    };
    if !generation.profile.current() {
        return (client, Err(DialogueUnavailable::FileUnreadable));
    }
    let session = &generation.binding.session;
    let located = match session.verification {
        AdapterVerification::Pending => Err(DialogueUnavailable::SessionPending),
        AdapterVerification::Unverified => Err(DialogueUnavailable::SessionUnverified),
        AdapterVerification::Verified if session.id.is_none() => {
            Err(DialogueUnavailable::SessionPending)
        }
        AdapterVerification::Verified => match source.locate(generation) {
            Located::Found(path) if generation.profile.current() => Ok(path),
            Located::Found(_) => Err(DialogueUnavailable::FileUnreadable),
            Located::Unavailable(reason) => Err(reason),
        },
    };
    (client, located)
}

/// Answer `dialogue.read` for a generation whose adapter state the store holds.
pub fn read(
    generation: &Generation,
    args: &DialogueReadArgs,
) -> Result<DialogueReadResult, ReadError> {
    read_with(generation, args, ReadOptions::default())
}

pub(crate) fn read_with(
    generation: &Generation,
    args: &DialogueReadArgs,
    options: ReadOptions,
) -> Result<DialogueReadResult, ReadError> {
    options.check()?;
    let (client, located) = locate(generation);
    let path = match located {
        Ok(path) => path,
        Err(DialogueUnavailable::FileMissing)
            if generation.awaiting_first_transcript(crate::supervisor::now()) =>
        {
            if args.after.is_some_and(|offset| offset > 0)
                || args.before.is_some_and(|offset| offset > 0)
            {
                return Err(ReadError::Expired);
            }
            return Ok(DialogueReadResult {
                state: DialogueState::Available,
                client,
                reason: None,
                codex_setup: None,
                session_id: generation.binding.session.id.clone(),
                generation: Some(generation.generation),
                items: Some(Vec::new()),
                speech_replies: Vec::new(),
                start: Some(0),
                end: Some(0),
                size: Some(0),
                older: Some(false),
                more: Some(false),
            });
        }
        Err(reason) => return Ok(DialogueReadResult::unavailable(client, reason)),
    };
    if !generation.profile.current() {
        return Ok(DialogueReadResult::unavailable(
            client,
            DialogueUnavailable::FileUnreadable,
        ));
    }
    let page = read_file(
        client,
        &path,
        generation.binding.session.id.clone(),
        generation.generation,
        args,
        options,
    );
    if !generation.profile.current() {
        return Ok(DialogueReadResult::unavailable(
            client,
            DialogueUnavailable::FileUnreadable,
        ));
    }
    page
}

pub(crate) fn read_file(
    client: AccountClient,
    path: &std::path::Path,
    session_id: Option<String>,
    generation: u64,
    args: &DialogueReadArgs,
    options: ReadOptions,
) -> Result<DialogueReadResult, ReadError> {
    options.check()?;
    let Some(source) = source(client) else {
        return Ok(DialogueReadResult::unavailable(
            client,
            DialogueUnavailable::UnsupportedClient,
        ));
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, 200) as usize;
    let page = match args.after {
        Some(after) => page::after_with(path, source, after, limit, options),
        None => page::before_with(path, source, args.before, limit, options),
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
        codex_setup: None,
        session_id,
        generation: Some(generation),
        items: Some(page.items),
        speech_replies: Vec::new(),
        start: Some(page.start),
        end: Some(page.end),
        size: Some(page.size),
        older: Some(page.start > 0),
        more: Some(page.more),
    })
}

/// Whether the client's record at `path` holds a message to the agent that is exactly one of
/// `texts`, dated `since` or later. Each of `texts` begins with `mark`. `tail` reads only that
/// many bytes from the end.
pub(crate) fn holds_message(
    client: AccountClient,
    path: &std::path::Path,
    (mark, texts): (&str, &[String]),
    since: i64,
    tail: Option<u64>,
) -> io::Result<bool> {
    let source = source(client).ok_or(io::ErrorKind::Unsupported)?;
    let from = match tail {
        Some(tail) => std::fs::metadata(path)?.len().saturating_sub(tail),
        None => 0,
    };
    page::any(path, source, from, mark.as_bytes(), |item| {
        let DialogueItem::Message {
            role: DialogueRole::User,
            text,
            at,
            ..
        } = item
        else {
            return false;
        };
        texts.iter().any(|wanted| wanted == text.trim())
            && at
                .as_deref()
                .and_then(crate::wire::accounts::parse_limit_timestamp)
                .is_none_or(|at| at >= since)
    })
}

/// How long a generation whose file was not found waits before the search runs
/// again (a Codex search walks a folder tree).
const RETRY_MS: i64 = 5_000;

/// What the adapter tick keeps of one generation's dialogue file: which session it
/// located the file for, and the length it last saw. The tick asks the client's
/// `Source` for the file once per session and then only reads its length, so the
/// growth of any verified generation is seen the same way.
#[derive(Default)]
pub(crate) struct Watch {
    session: Option<String>,
    path: Option<PathBuf>,
    size: Option<u64>,
    retry_at: i64,
    awaiting_first: bool,
    /// Where the calls are read on from, and whether something may stand there.
    calls: Option<(calls::Place, bool)>,
}

impl Watch {
    /// Where new calls may stand in the record.
    pub(crate) fn unread(&self) -> Option<calls::Place> {
        let (place, unread) = self.calls.as_ref()?;
        unread.then(|| place.clone())
    }

    /// The calls after `place` were read up to `next`. Another session's place stays as it is.
    pub(crate) fn read(&mut self, place: &calls::Place, next: u64, more: bool) {
        if let Some((current, unread)) = self.calls.as_mut().filter(|(now, _)| now == place) {
            current.from = next;
            *unread = more;
        }
    }

    /// Whether the file was seen before.
    pub(crate) fn known(&self) -> bool {
        self.size.is_some()
    }

    /// The file's length when it differs from the one last seen: the size
    /// `terminal.dialogue_updated` carries. A binding that is not verified, or the
    /// session changing (`/clear`, a new session), forgets the file.
    pub(crate) fn grown(&mut self, generation: &Generation, now: i64) -> Option<u64> {
        if !generation.profile.current() {
            let old = std::mem::take(self);
            return (old.size.is_some() || old.awaiting_first).then_some(0);
        }
        let session = &generation.binding.session;
        let id = match (&session.verification, &session.id) {
            (AdapterVerification::Verified, Some(id)) => id,
            _ => {
                *self = Self::default();
                return None;
            }
        };
        if self.session.as_ref() != Some(id) {
            *self = Self {
                session: Some(id.clone()),
                ..Self::default()
            };
        }
        let awaiting_first = generation.awaiting_first_transcript(now);
        let wait_ended = self.awaiting_first && !awaiting_first;
        let path = match &self.path {
            Some(path) => path.clone(),
            None if now < self.retry_at && !wait_ended => return None,
            None => match locate(generation).1 {
                Ok(path) => {
                    self.awaiting_first = false;
                    self.path.insert(path).clone()
                }
                Err(reason) => {
                    self.retry_at = now + RETRY_MS;
                    let still_waiting =
                        reason == DialogueUnavailable::FileMissing && awaiting_first;
                    let was_waiting = std::mem::replace(&mut self.awaiting_first, still_waiting);
                    // A view that held the empty page needs to read the missing-file state.
                    return (was_waiting && !still_waiting).then_some(0);
                }
            },
        };
        let metadata = std::fs::metadata(&path);
        if !generation.profile.current() {
            let old = std::mem::take(self);
            return (old.size.is_some() || old.awaiting_first).then_some(0);
        }
        match metadata {
            Ok(metadata) => {
                let size = metadata.len();
                let grown = self.size.replace(size) != Some(size);
                if grown {
                    let from = match (&self.calls, generation.binding.session_mode) {
                        (Some((place, _)), _) => place.from,
                        (None, AdapterSessionMode::New) => 0,
                        // What a resumed session did before is not of this turn.
                        (None, AdapterSessionMode::Resume) => size,
                    };
                    let client = generation.binding.client;
                    self.calls = Some((calls::Place { client, path, from }, true));
                }
                grown.then_some(size)
            }
            Err(_) => {
                // The file is gone or moved: search again after the pause.
                self.path = None;
                self.size = None;
                self.retry_at = now + RETRY_MS;
                None
            }
        }
    }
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
fn summarize(text: &str, options: ReadOptions) -> String {
    let mut line = String::new();
    let scan_chars = if options.filter.is_some() {
        SUMMARY_CHARS
            + crate::handover::FILTER_MARKERS
                .iter()
                .map(|marker| marker.len())
                .max()
                .unwrap_or(0)
    } else {
        SUMMARY_CHARS
    };
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        if line.chars().count() > scan_chars {
            break;
        }
    }
    let (mut summary, cut) = clip(&line, SUMMARY_CHARS);
    if cut
        && options.filter.is_some()
        && let Some(start) = summary.rfind('[')
        && let Some(marker) = crate::handover::FILTER_MARKERS.into_iter().find(|marker| {
            line[start..].starts_with(marker) && start + marker.len() > summary.len()
        })
    {
        summary = clip(&line[..start], SUMMARY_CHARS - marker.len()).0;
        summary.push_str(marker);
    }
    summary
}

/// A record's own time in the wire's form, if it has a valid one.
pub(super) fn at(value: &Value) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|date| timestamp(date.timestamp_millis()))
}

/// Builds one line's items with their `offset` and index.
pub(super) struct Items<'a> {
    offset: u64,
    at: Option<String>,
    items: Vec<DialogueItem>,
    options: ReadOptions<'a>,
    from: Option<DialogueSender>,
}

impl<'a> Items<'a> {
    pub(super) fn new(offset: u64, at: Option<String>, options: ReadOptions<'a>) -> Self {
        Self {
            offset,
            at,
            items: Vec::new(),
            options,
            from: None,
        }
    }

    /// Signs the line's user messages by the id of its record.
    pub(super) fn record(&mut self, id: &Value) {
        self.from = id
            .as_str()
            .zip(self.options.senders)
            .and_then(|(id, senders)| senders.get(id))
            .cloned();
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

    /// Whether the person's pastes are read without their wrappers. A filtered text is not: it
    /// is changed after the reader, and the places of the pastes would not hold.
    pub(super) fn unwraps_pastes(&self) -> bool {
        self.options.unwrap_pastes && self.options.filter.is_none()
    }

    /// The person's message, with the byte ranges of `text` that they pasted.
    pub(super) fn pasted_message(&mut self, text: &str, pastes: &[Range<usize>]) {
        self.push_message(DialogueRole::User, text, pastes, false);
    }

    pub(super) fn message(&mut self, role: DialogueRole, text: &str) {
        self.message_with_truncation(role, text, false);
    }

    pub(super) fn message_with_truncation(
        &mut self,
        role: DialogueRole,
        text: &str,
        source_truncated: bool,
    ) {
        self.push_message(role, text, &[], source_truncated);
    }

    fn push_message(
        &mut self,
        role: DialogueRole,
        text: &str,
        pastes: &[Range<usize>],
        source_truncated: bool,
    ) {
        if text.trim().is_empty() {
            return;
        }
        if let Some((offset, n, at)) = self.next() {
            let (text, truncated) = clip(
                &self.options.text(text),
                self.options.message_chars.unwrap_or(MESSAGE_CHARS),
            );
            // The cut may fall inside a paste, whose range then ends with the text.
            let units = |end: usize| u32::try_from(text[..end].encode_utf16().count()).unwrap_or(0);
            let pastes = pastes
                .iter()
                .filter(|paste| paste.start < text.len())
                .map(|paste| DialoguePaste {
                    start: units(paste.start),
                    end: units(paste.end.min(text.len())),
                })
                .collect();
            self.items.push(DialogueItem::Message {
                offset,
                n,
                at,
                role,
                from: self.from.clone().filter(|_| role == DialogueRole::User),
                text,
                truncated: truncated || source_truncated,
                pastes,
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
                summary: summarize(&self.options.text(summary), self.options),
            });
        }
    }

    pub(super) fn tool_result(&mut self, call_id: &str, text: &str, is_error: bool) {
        self.tool_result_with_truncation(call_id, text, is_error, false);
    }

    pub(super) fn tool_result_with_truncation(
        &mut self,
        call_id: &str,
        text: &str,
        is_error: bool,
        source_truncated: bool,
    ) {
        if let Some((offset, n, at)) = self.next() {
            let (text, truncated) = clip(&self.options.text(text), RESULT_CHARS);
            self.items.push(DialogueItem::ToolResult {
                offset,
                n,
                at,
                call_id: clip(call_id, 128).0,
                text,
                truncated: truncated || source_truncated,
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
                text: clip(self.options.text(text).trim(), RESULT_CHARS).0,
            });
        }
    }

    pub(super) fn compaction(&mut self, summary: &str) {
        if let Some((offset, n, at)) = self.next() {
            let (text, truncated) = clip(self.options.text(summary).trim(), MESSAGE_CHARS);
            self.items.push(DialogueItem::Compaction {
                offset,
                n,
                at,
                text,
                truncated,
            });
        }
    }

    pub(super) fn notice(&mut self, notice: DialogueNotice) {
        if let Some((offset, n, at)) = self.next() {
            self.items.push(DialogueItem::Notice {
                offset,
                n,
                at,
                notice,
            });
        }
    }

    pub(super) fn finish(self) -> Vec<DialogueItem> {
        self.items
    }
}

#[cfg(test)]
mod tests;
