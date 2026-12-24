//! A model whose provider had no capacity (pick.md, "An overloaded model"): what a generation
//! keeps of such a refusal. Each adapter reads its own client's record (adapters.md 6.7).

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::claude::Generation;
use crate::pick::{CAPACITY_BLOCK_MS, Effort};

/// The HTTP status of an overloaded model, for Claude Code and for Qwen Code.
pub(crate) const OVERLOADED: u64 = 529;

/// The last refusal of one model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Overload {
    /// As the client's record names it for the failed turn.
    pub(crate) model: String,
    /// Codex only. `None` stands for every effort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) effort: Option<Effort>,
    /// When that turn ended.
    pub(crate) at: i64,
}

/// The last turn that a `StopFailure` ended, until the session's record says what refused it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FailedTurn {
    pub(crate) at: i64,
    pub(crate) evidence: Evidence,
}

/// What finds the turn's error in the record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    /// The time of the turn's prompt, and the model that the hook named: the record has none.
    Claude {
        model: String,
        since: i64,
    },
    Qwen {
        prompt: String,
    },
}

impl Generation {
    pub(crate) fn overloaded(&mut self, mut new: Overload) {
        // The same record, read again.
        if (self.overloads.iter()).any(|entry| entry.model == new.model && entry.at == new.at) {
            return;
        }
        // What is over is dropped, and so is an entry dated after this one: the clock ran ahead
        // when it was made and has been set back.
        self.overloads
            .retain(|entry| (0..CAPACITY_BLOCK_MS).contains(&(new.at - entry.at)));
        if let Some(at) = (self.overloads.iter()).position(|entry| entry.model == new.model) {
            // No effort is the lowest: it stands for all of them.
            new.effort = new.effort.min(self.overloads.remove(at).effort);
        }
        self.overloads.push(new);
    }
}

/// The last `bytes` of a record. Its first line can be cut, and is no JSON then.
pub(super) fn tail(path: &Path, bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(bytes).read_to_end(&mut tail).ok()?;
    Some(String::from_utf8_lossy(&tail).into_owned())
}
