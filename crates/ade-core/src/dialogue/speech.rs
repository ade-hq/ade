//! Final reply evidence, read from the same session the Dialogue is allowed to show.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    ops::Range,
};

use ade_platform::Paths;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    agents::managed::{Queue, queue_path},
    claude::Generation,
    wire::{
        agents::{AccountClient, AdapterNote, DialogueItem, DialogueRole, ManagedTurnState},
        speech::Reply,
    },
};

const LOOK_AROUND: u64 = 2 * 1024 * 1024;
const MAX_LINE: u64 = 512 * 1024;

struct Candidate {
    offset: u64,
    n: u32,
    text: String,
}

pub(crate) fn references(
    paths: &dyn Paths,
    generation: &Generation,
    terminal: &str,
    span: Range<u64>,
    items: &[DialogueItem],
    follow: bool,
) -> Vec<Reply> {
    if !follow && !items.iter().any(assistant) {
        return Vec::new();
    }
    // A completion row can appear in a later page than the assistant text.
    let first = if follow {
        span.start
            .saturating_sub(LOOK_AROUND.saturating_sub(span.end - span.start))
    } else {
        span.start
    };
    candidates(paths, generation, terminal, first..span.end)
        .unwrap_or_default()
        .into_iter()
        .filter(|candidate| {
            candidate.offset < span.start
                || items.iter().any(|item| {
                    matches!(item, DialogueItem::Message {
                    role: DialogueRole::Assistant, offset, n, ..
                } if *offset == candidate.offset && *n == candidate.n)
                })
        })
        .filter_map(|candidate| reference(generation, terminal, &candidate))
        .collect()
}

pub(crate) fn resolve(paths: &dyn Paths, generation: &Generation, reply: &Reply) -> Option<String> {
    if generation.generation != reply.generation
        || generation.binding.session.id.as_deref() != Some(&reply.session_id)
    {
        return None;
    }
    let span = reply.offset..reply.offset.checked_add(1)?;
    candidates(paths, generation, &reply.terminal_id, span)?
        .into_iter()
        .find(|candidate| {
            reference(generation, &reply.terminal_id, candidate).as_ref() == Some(reply)
        })
        .map(|candidate| candidate.text)
}

fn assistant(item: &DialogueItem) -> bool {
    matches!(
        item,
        DialogueItem::Message {
            role: DialogueRole::Assistant,
            ..
        }
    )
}

fn reference(generation: &Generation, terminal: &str, candidate: &Candidate) -> Option<Reply> {
    let session = generation.binding.session.id.as_ref()?;
    let mut digest = Sha256::new();
    digest.update(terminal.as_bytes());
    digest.update(generation.generation.to_be_bytes());
    digest.update(session.as_bytes());
    digest.update(candidate.offset.to_be_bytes());
    digest.update(candidate.n.to_be_bytes());
    digest.update(candidate.text.as_bytes());
    Some(Reply {
        terminal_id: terminal.into(),
        generation: generation.generation,
        session_id: session.clone(),
        offset: candidate.offset,
        n: candidate.n,
        reply_id: hex::encode(digest.finalize()),
    })
}

fn candidates(
    paths: &dyn Paths,
    generation: &Generation,
    terminal: &str,
    span: Range<u64>,
) -> Option<Vec<Candidate>> {
    let client = generation.binding.client;
    let managed = generation
        .binding
        .notes
        .contains(&AdapterNote::ManagedDialogue);
    if client != AccountClient::Codex && !(client == AccountClient::ClaudeCode && managed) {
        return None;
    }
    let (_, located) = super::locate(generation);
    let path = located.ok()?;
    let file = ade_platform::open_regular_nofollow(&path).ok()?;
    let size = file.metadata().ok()?.len();
    if span.end > size || span.end.saturating_sub(span.start) > LOOK_AROUND {
        return None;
    }
    let mut reader = BufReader::new(file);
    let session = generation.binding.session.id.as_deref()?;
    let mut buffer = Vec::new();
    if client == AccountClient::Codex {
        let first = (&mut reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut buffer)
            .ok()?;
        let header: Value = serde_json::from_slice(&buffer).ok()?;
        if first == 0 || header["type"] != "session_meta" || header["payload"]["id"] != session {
            return None;
        }
    }
    let mut offset = span.start.saturating_sub(LOOK_AROUND);
    let end = size.min(span.end.saturating_add(LOOK_AROUND));
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut reader = reader.take(end - offset);
    if offset > 0 {
        offset += reader.skip_until(b'\n').ok()? as u64;
    }
    let mut codex = Codex::default();
    let mut claude = Claude::default();
    let mut result = Vec::new();
    while offset < end {
        buffer.clear();
        let bytes = (&mut reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut buffer)
            .ok()?;
        if bytes == 0 {
            break;
        }
        if buffer.last() != Some(&b'\n') {
            // Discard incomplete/oversize rows and any turn whose rows they obscured.
            codex = Codex::default();
            claude = Claude::default();
            offset += bytes as u64 + reader.skip_until(b'\n').ok()? as u64;
            continue;
        }
        match serde_json::from_slice::<Value>(&buffer) {
            Ok(row) if client == AccountClient::Codex => {
                result.extend(
                    codex
                        .row(&row, offset)
                        .filter(|reply| span.contains(&reply.offset)),
                );
            }
            Ok(row) => {
                claude.row(&row, offset, session);
            }
            Err(_) => {
                codex = Codex::default();
                claude = Claude::default();
            }
        }
        offset += bytes as u64;
    }
    if client == AccountClient::ClaudeCode {
        let path = queue_path(paths, terminal, Uuid::parse_str(session).ok()?);
        let queue = Queue::load(&path).ok()?;
        result.extend(claude.finished.into_iter().filter_map(|(id, candidate)| {
            let candidate = candidate?;
            (span.contains(&candidate.offset)
                && queue
                    .view(Some(id), false)
                    .submission
                    .is_some_and(|turn| turn.state == ManagedTurnState::Complete))
            .then_some(candidate)
        }));
    }
    generation.profile.current().then_some(result)
}

#[derive(Default)]
struct Codex {
    turn: Option<String>,
    last: Option<Candidate>,
    seen: HashSet<[u8; 32]>,
    repeated: bool,
}

impl Codex {
    fn row(&mut self, row: &Value, offset: u64) -> Option<Candidate> {
        let payload = &row["payload"];
        let kind = payload["type"].as_str();
        match (row["type"].as_str(), kind) {
            (Some("event_msg"), Some("task_started")) => {
                *self = Self::default();
                if root_turn(payload) {
                    self.turn = payload["turn_id"].as_str().map(str::to_owned);
                }
            }
            (Some("event_msg"), Some("task_complete")) => {
                let finished = std::mem::take(self);
                if finished.turn.as_deref() == payload["turn_id"].as_str()
                    && root_turn(payload)
                    && payload["error"].is_null()
                    && !finished.repeated
                {
                    return finished.last.filter(|last| {
                        payload["last_agent_message"].as_str() == Some(last.text.as_str())
                    });
                }
            }
            (Some("event_msg"), Some("error" | "stream_error" | "turn_aborted")) => {
                *self = Self::default();
            }
            (Some("response_item"), Some("message")) if self.turn.is_some() => {
                if payload["role"] == "assistant" {
                    let text = payload_text(payload, "output_text");
                    self.last = None;
                    if let Some(text) = text {
                        let digest = Sha256::digest(text.as_bytes()).into();
                        self.repeated = !self.seen.insert(digest);
                        if payload["phase"].is_null() || payload["phase"] == "final_answer" {
                            self.last = Some(Candidate { offset, n: 0, text });
                        }
                    }
                } else {
                    self.last = None;
                }
            }
            (Some("response_item"), Some("reasoning")) => self.last = None,
            (Some("response_item"), _) => self.last = None,
            _ => {}
        }
        None
    }
}

fn root_turn(payload: &Value) -> bool {
    payload["turn_id"].as_str().is_some_and(|id| {
        !id.is_empty()
            && payload["root_turn_id"] == id
            && payload["turn_attribution"]["parent_turn_id"].is_null()
    })
}

fn payload_text(payload: &Value, kind: &str) -> Option<String> {
    let parts = payload["content"].as_array()?;
    let text = parts
        .iter()
        .filter(|part| part["type"] == kind)
        .map(|part| part["text"].as_str())
        .collect::<Option<Vec<_>>>()?
        .join("\n\n");
    (!text.trim().is_empty() && text.len() <= crate::speech::MAX_REPLY_BYTES).then_some(text)
}

#[derive(Default)]
struct Claude {
    turns: HashMap<Uuid, Uuid>,
    finished: HashMap<Uuid, Option<Candidate>>,
}

impl Claude {
    fn row(&mut self, row: &Value, offset: u64, session: &str) {
        if row["sessionId"] != session || row["isSidechain"] == true {
            return;
        }
        let parse = |key: &str| {
            row[key]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
        };
        let Some(id) = parse("uuid") else { return };
        let message = &row["message"];
        let parent = parse("parentUuid").and_then(|parent| self.turns.get(&parent).copied());
        if let Some(turn) = parent {
            self.turns.insert(id, turn);
        }
        if row["isSidechain"] != false || row["isMeta"] == true {
            return;
        }
        match row["type"].as_str() {
            Some("user")
                if (message["content"].is_string()
                    || message["content"].as_array().is_some_and(|parts| {
                        !parts.is_empty()
                            && parts.iter().all(|part| {
                                matches!(part["type"].as_str(), Some("text" | "image" | "document"))
                            })
                    }))
                    && row["isCompactSummary"] != true =>
            {
                self.turns.insert(id, id);
            }
            Some("assistant" | "user") => {
                let Some(turn) = parent else { return };
                let text = (row["type"] == "assistant"
                    && row["isApiErrorMessage"] != true
                    && message["model"] != "<synthetic>"
                    && message["stop_reason"] == "end_turn"
                    && message["content"].as_array().is_some_and(|parts| {
                        parts.iter().all(|part| {
                            matches!(
                                part["type"].as_str(),
                                Some("text" | "thinking" | "redacted_thinking")
                            )
                        })
                    }))
                .then(|| payload_text(message, "text"))
                .flatten();
                if let Some(text) = text {
                    let Entry::Vacant(entry) = self.finished.entry(turn) else {
                        self.finished.insert(turn, None);
                        return;
                    };
                    let n = message["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|part| {
                            part["type"] == "text"
                                && part["text"].as_str().is_some_and(|t| !t.trim().is_empty())
                        })
                        .count()
                        .saturating_sub(1) as u32;
                    entry.insert(Some(Candidate { offset, n, text }));
                } else if self.finished.contains_key(&turn) {
                    self.finished.insert(turn, None);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "speech_tests.rs"]
mod tests;
