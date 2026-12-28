//! What Claude Code says at the end of a turn (tasks.md 2.4). The fields of `Stop` and of a
//! refusal are as recorded with 2.1.357; the other kinds of background work are documented
//! (https://code.claude.com/docs/en/hooks#stop-input).

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde_json::Value;

use super::Generation;
use crate::{
    agents::{
        codex_binding, open_wait,
        overload::{self, Evidence, FailedTurn, OVERLOADED, Overload},
        qwen,
        turn_end::{Named, OwnTask, TaskKind, TurnOutcome, WakeUp},
    },
    wire::{
        JsonObject,
        accounts::parse_limit_timestamp,
        agents::{AccountClient, AdapterNote, AdapterState},
    },
};

/// The end of the session's record that holds the refusal of the turn that just failed.
const TAIL: u64 = 256 * 1024;
/// How long after a failed turn the running core asks its record for a refusal. The hook and the
/// record are written apart, and the lead hears of a failed turn only after this time.
const REFUSAL_BOUND_MS: i64 = 60_000;

impl Generation {
    /// Reads the end of a turn from a hook report, before the report changes the display state.
    pub(super) fn claude_turn(&mut self, event: Option<&str>, body: &JsonObject, at: i64) {
        let (outcome, code, named) = match event {
            // A tool or a request after the end: something of the agent's still works.
            Some("PostToolUse") => return self.turn.began(),
            Some("Stop") => (TurnOutcome::Done, None, named(body, at)),
            Some("StopFailure") => {
                let model = body.get("model").and_then(Value::as_str).map(str::to_owned);
                self.failed_turn =
                    model
                        .zip(self.last_prompt_submit)
                        .map(|(model, since)| FailedTurn {
                            at,
                            evidence: Evidence::Claude { model, since },
                        });
                let code = body.get("error").and_then(Value::as_str);
                (outcome(code), code, Named::default())
            }
            // The state table of adapters.md 6.2 has the same condition.
            Some("Interrupt")
                if matches!(
                    self.binding.state,
                    AdapterState::Running | AdapterState::WaitingApproval
                ) && !self.binding.notes.contains(&AdapterNote::ManagedDialogue) =>
            {
                (TurnOutcome::Interrupted, None, Named::default())
            }
            _ => return,
        };
        self.turn.ended(at, outcome, code, named);
        self.turn.kept_wait = event == Some("Stop") && open_wait::named(body);
    }

    /// The last chance to read the turn's end, as the generation ends: the client can have written
    /// it to its record after the core's last look. That can be long ago when the core was not
    /// running, so no time bounds this one read.
    pub(crate) fn read_turn_end(&mut self) {
        if self.profile.current() {
            codex_binding::read_turn(self);
            self.read_refusal();
            self.read_overload();
        }
    }

    /// The looks of a running core, soon after the turn failed.
    pub(crate) fn find_refusal(&mut self, at: i64) {
        let end = self.turn.end.as_ref();
        if end.is_some_and(|end| at.saturating_sub(end.at) <= REFUSAL_BOUND_MS) {
            self.read_refusal();
        }
        // The next prompt can come before this record.
        let failed = self.failed_turn.as_ref();
        if failed.is_some_and(|turn| at.saturating_sub(turn.at) <= REFUSAL_BOUND_MS) {
            self.read_overload();
        }
    }

    /// `StopFailure` gives a refusal for content the same error as any bad request. Only the
    /// session's record tells it, by an entry dated since the turn's prompt.
    fn read_refusal(&mut self) {
        let Some(prompt) = self.last_prompt_submit else {
            return;
        };
        let open = self.turn.end.as_ref().is_some_and(|end| {
            end.outcome == TurnOutcome::Failed && end.code.as_deref() != Some("rate_limit")
        });
        if self.binding.client != AccountClient::ClaudeCode || !open {
            return;
        }
        let Ok(Some(transcript)) = self.transcript() else {
            return;
        };
        let Some(category) = refusal(&transcript.path, prompt) else {
            return;
        };
        if self.profile.current()
            && let Some(end) = &mut self.turn.end
        {
            end.outcome = TurnOutcome::Refused;
            end.code = category;
        }
    }

    /// `StopFailure` gives an overloaded model the same error as any fault of the server, so the
    /// session's record decides (adapters.md 6.7).
    fn read_overload(&mut self) {
        let Some(turn) = self.failed_turn.clone() else {
            return;
        };
        let Ok(Some(transcript)) = self.transcript() else {
            return;
        };
        let refused = match turn.evidence {
            Evidence::Claude { model, since } => api_error(&transcript.path, since)
                .map(|status| (status == Some(OVERLOADED)).then_some(model)),
            Evidence::Qwen { prompt } => qwen::overloaded(&transcript.path, &prompt),
        };
        // Until the record has the error of this turn, nothing is known.
        let Some(refused) = refused.filter(|_| self.profile.current()) else {
            return;
        };
        self.failed_turn = None;
        if let Some(model) = refused {
            self.overloaded(Overload {
                model,
                effort: None,
                at: turn.at,
            });
        }
    }
}

fn outcome(error: Option<&str>) -> TurnOutcome {
    match error {
        Some("authentication_failed") => TurnOutcome::SignedOut,
        _ => TurnOutcome::Failed,
    }
}

/// Both lists are there in every `Stop` since 2.1.145, empty when nothing goes on. A missing one
/// says nothing.
fn named(body: &JsonObject, at: i64) -> Named {
    let list = |key: &str| body.get(key).and_then(Value::as_array);
    let (tasks, crons) = (list("background_tasks"), list("session_crons"));
    Named {
        whole: tasks.is_some() && crons.is_some(),
        tasks: tasks
            .into_iter()
            .flatten()
            .map(|row| task(row, at))
            .collect(),
        wake_ups: crons
            .into_iter()
            .flatten()
            .map(|row| WakeUp {
                at: row["next_fire_at"].as_i64(),
            })
            .collect(),
    }
}

/// Every entry is work in flight, whatever its type. The command itself is not kept.
fn task(row: &Value, at: i64) -> OwnTask {
    let wait = open_wait::own_wait(row);
    OwnTask {
        id: row["id"].as_str().map(str::to_owned),
        kind: match row["type"].as_str() {
            Some("shell") if wait.is_some() => TaskKind::EventWait,
            Some("shell") => TaskKind::Command,
            Some("subagent") => TaskKind::Subagent,
            Some("monitor") => TaskKind::Monitor,
            _ => TaskKind::Other,
        },
        since: at,
        listens: wait.is_some_and(open_wait::listens),
        awaits_more: wait.is_some_and(|wait| !open_wait::listens(wait)),
    }
}

/// The category of the last refusal that ended a request of this turn, `Some(None)` when the
/// entry names none. A refused answer that the client's own repeat got through leaves no such
/// entry.
fn refusal(path: &Path, prompt: i64) -> Option<Option<String>> {
    let mut file = File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail).ok()?;
    String::from_utf8_lossy(&tail)
        .lines()
        .rev()
        .filter(|line| line.contains("model_refusal_no_fallback"))
        // A line cut by the start of the tail is no JSON.
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| {
            row["type"] == "system"
                && row["subtype"] == "model_refusal_no_fallback"
                && row["isSidechain"] != true
                && row["timestamp"]
                    .as_str()
                    .and_then(parse_limit_timestamp)
                    .is_some_and(|at| at >= prompt)
        })
        .map(|row| row["apiRefusalCategory"].as_str().map(str::to_owned))
}

/// The HTTP status of the error that ended the main conversation's last failed request since the
/// prompt, `Some(None)` when the entry has none, as for a refused connection. The client's own
/// retries are entries of another kind.
fn api_error(path: &Path, prompt: i64) -> Option<Option<u64>> {
    api_error_record(path, prompt).map(|row| row["apiErrorStatus"].as_u64())
}

fn api_error_record(path: &Path, prompt: i64) -> Option<Value> {
    overload::tail(path, TAIL)?
        .lines()
        .rev()
        .filter(|line| line.contains("isApiErrorMessage"))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| {
            row["type"] == "assistant"
                && row["isApiErrorMessage"] == true
                && row["isSidechain"] != true
                && row["timestamp"]
                    .as_str()
                    .and_then(parse_limit_timestamp)
                    .is_some_and(|at| at >= prompt)
        })
}

impl Generation {
    pub(crate) fn claude_billing_failure(&self) -> bool {
        let Some(prompt) = self.last_prompt_submit else {
            return false;
        };
        let Ok(Some(transcript)) = self.transcript() else {
            return false;
        };
        api_error_record(&transcript.path, prompt).is_some_and(|row| {
            row["apiErrorStatus"].as_u64() == Some(400) && row["error"] == "billing_error"
        }) && self.profile.current()
    }
}
