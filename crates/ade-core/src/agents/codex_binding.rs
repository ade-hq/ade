//! homes.md 3.3: a Codex generation's own hook reports, already admitted by the native-process
//! check, bind its new session and show approvals (adapters.md 5.2 and 6.3 as 3.3 amends them).

use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use serde_json::Value;
use uuid::Uuid;

use super::{
    claude::{Confirmation, Generation, SessionStartEvidence, StartSource},
    overload::{self, Overload},
    turn_end::{Named, TurnOutcome},
};
use crate::{
    pick::Effort,
    wire::{
        accounts::{AccountClient, parse_limit_timestamp},
        agents::{
            AdapterBoundBy, AdapterReportSource, AdapterSessionMode, AdapterState,
            AdapterVerification, ReportArgs,
        },
    },
};

/// How much of the end of a rollout the display state reads.
const TAIL: u64 = 256 * 1024;
/// How much of it is searched for the model of a refused turn, once for each refusal: a turn can
/// write far more than the display state reads.
const TURN_TAIL: u64 = 8 * 1024 * 1024;
/// The provider had no capacity for the model (`CodexErrorInfo::ServerOverloaded`).
const SERVER_OVERLOADED: &str = "server_overloaded";

/// Applies an admitted Codex report to the generation; `true` when the binding changed.
pub(crate) fn observe(state: &mut Generation, report: &ReportArgs, at: i64) -> bool {
    if report.truncated || state.binding.state == AdapterState::Ended {
        return false;
    }
    let before = state.binding.clone();
    let text = |name: &str| report.payload.get(name).and_then(Value::as_str);
    let bound_id = state.binding.session.id.clone();
    let bound = bound_id.is_some();
    let same_session = text("session_id").is_some() && text("session_id") == bound_id.as_deref();
    match (report.source, report.event.as_deref()) {
        (AdapterReportSource::CodexHook, Some("SessionStart"))
            if !bound
                && state.binding.session_mode == AdapterSessionMode::New
                && text("source") == Some("startup") =>
        {
            if let Some(id) = text("session_id").filter(|id| !id.is_empty()) {
                state.bind(id, AdapterBoundBy::Launch, at);
                if matches!(
                    state.binding.state,
                    // `WaitingApproval` before the binding is the hook review, answered by now.
                    AdapterState::Starting | AdapterState::Unknown | AdapterState::WaitingApproval
                ) {
                    state.state(AdapterState::WaitingInput, at);
                }
            }
        }
        // homes.md 3.3: a resume binds when the admitted process reports the expected id.
        (AdapterReportSource::CodexHook, Some("SessionStart"))
            if state.binding.session_mode == AdapterSessionMode::Resume
                && state.binding.session.verification == AdapterVerification::Pending
                && text("session_id").is_some_and(|id| !id.is_empty()) =>
        {
            let id = text("session_id").unwrap_or_default();
            let source = match text("source") {
                Some("resume") => StartSource::Resume,
                Some("startup") => StartSource::Startup,
                _ => StartSource::Other,
            };
            let confirmed = same_session && source == StartSource::Resume;
            let evidence = SessionStartEvidence {
                generation: state.generation,
                source,
                session_id: id.into(),
                transcript_path: None,
            };
            if confirmed {
                state.confirmation = Some(Confirmation::Confirmed(evidence));
                state.bind(id, AdapterBoundBy::Launch, at);
                if matches!(
                    state.binding.state,
                    AdapterState::Starting | AdapterState::Unknown | AdapterState::WaitingApproval
                ) {
                    state.state(AdapterState::WaitingInput, at);
                }
            } else {
                state.confirmation = Some(Confirmation::Mismatch(evidence));
                state.unverify(at);
            }
        }
        // adapters.md 5.2: the admitted process reports another session, so the binding no longer
        // names what runs; a resume of the bound session keeps it.
        (AdapterReportSource::CodexHook, Some("SessionStart"))
            if bound && !same_session && text("session_id").is_some_and(|id| !id.is_empty()) =>
        {
            state.unverify(at);
        }
        (AdapterReportSource::CodexHook, Some("PermissionRequest"))
            if same_session
                && state.binding.session.verification == AdapterVerification::Verified =>
        {
            state.state(AdapterState::WaitingApproval, at);
        }
        _ => {}
    }
    state.binding != before
}

struct RolloutState {
    shown: AdapterState,
    recorded: String,
    usage_limit_completion: bool,
    completed_turn: Option<String>,
    turn_started: Option<i64>,
    key_turn_answered: Option<bool>,
    /// When the last turn began.
    began: Option<i64>,
    /// The turn ended by itself, without an error.
    done: bool,
    /// How the record ended its turn, with the code of an error.
    end: Option<(TurnOutcome, Option<String>)>,
    /// When the last turn that was done ended, also where a later one has begun since.
    last_done: Option<i64>,
    /// The last quota stop in the record, even if a later turn changed the display state.
    last_limit: Option<i64>,
}

pub(crate) struct KeyTurn {
    pub(crate) id: Uuid,
    pub(crate) started: i64,
    pub(crate) ended: i64,
    pub(crate) answered: bool,
}

fn key_turn_answered(payload: &Value, end: Option<&(TurnOutcome, Option<String>)>) -> Option<bool> {
    let (outcome, code) = end?;
    if matches!(outcome, TurnOutcome::Interrupted | TurnOutcome::Refused)
        || matches!(
            code.as_deref(),
            Some("usage_limit_exceeded" | "rate_limit_exceeded")
        )
        || payload
            .pointer("/error/codex_error_info/response_too_many_failed_attempts/http_status_code")
            .and_then(Value::as_u64)
            == Some(429)
    {
        return None;
    }
    match payload.get("last_agent_message")? {
        Value::Null => Some(false),
        Value::String(answer) if answer.trim().is_empty() => Some(false),
        Value::String(_) if *outcome == TurnOutcome::Done => Some(true),
        _ => None,
    }
}

/// How a turn ended by its closing record. The codes are those of Codex 0.180.0's source
/// (https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/protocol.rs
/// `CodexErrorInfo`); a code decides, never the message.
fn turn_end(payload: &Value) -> Option<(TurnOutcome, Option<String>)> {
    match payload["type"].as_str()? {
        "turn_aborted" => return Some((TurnOutcome::Interrupted, None)),
        "task_complete" | "turn_complete" => {}
        _ => return None,
    }
    if payload["error"].is_null() {
        return Some((TurnOutcome::Done, None));
    }
    let info = &payload["error"]["codex_error_info"];
    // A code that carries data is an object with the code as its one key.
    let code = info
        .as_str()
        .or_else(|| Some(info.as_object()?.keys().next()?.as_str()));
    let outcome = match code {
        Some("cyber_policy" | "bio_policy" | "misalignment_policy_violation") => {
            TurnOutcome::Refused
        }
        Some("unauthorized") => TurnOutcome::SignedOut,
        _ => TurnOutcome::Failed,
    };
    Some((outcome, code.map(str::to_owned)))
}

/// The display state and whether its record ended a turn at a subscription limit.
fn rollout_state(path: &Path) -> Option<RolloutState> {
    rollout_state_through(path, i64::MAX)
}

fn rollout_state_through(path: &Path, through: i64) -> Option<RolloutState> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if start > 0 {
        lines.next();
    }
    let mut shown = None;
    let mut shown_at = None;
    let mut limited = false;
    let mut turn = None;
    let mut last_done = None;
    let mut last_limit = None;
    for line in lines {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let at = record
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let Some(recorded) = parse_limit_timestamp(&at) else {
            continue;
        };
        if recorded > through || shown_at.is_some_and(|shown_at| recorded < shown_at) {
            continue;
        }
        let payload = &record["payload"];
        let usage_limit_completion = matches!(
            payload["type"].as_str(),
            Some("task_complete" | "turn_complete")
        ) && payload
            .pointer("/error/codex_error_info")
            .and_then(Value::as_str)
            == Some("usage_limit_exceeded");
        let next = match payload["type"].as_str() {
            Some("task_started" | "turn_started") => {
                limited = false;
                turn = payload["turn_id"]
                    .as_str()
                    .map(|id| (id.to_owned(), recorded));
                AdapterState::Running
            }
            Some("task_complete" | "turn_complete") if limited || usage_limit_completion => {
                limited = false;
                AdapterState::AtLimit
            }
            Some("task_complete" | "turn_complete" | "turn_aborted") => {
                limited = false;
                AdapterState::WaitingInput
            }
            Some("token_count")
                if payload
                    .pointer("/rate_limits/rate_limit_reached_type")
                    .is_some_and(|reached| !reached.is_null()) =>
            {
                limited = true;
                AdapterState::AtLimit
            }
            _ => continue,
        };
        let done = next == AdapterState::WaitingInput
            && payload["type"] != "turn_aborted"
            && payload["error"].is_null();
        if done {
            last_done = last_done.max(Some(recorded));
        }
        if next == AdapterState::AtLimit {
            last_limit = last_limit.max(Some(recorded));
        }
        let completed_turn = (next == AdapterState::WaitingInput
            && matches!(
                payload["type"].as_str(),
                Some("task_complete" | "turn_complete")
            ))
        .then(|| payload["turn_id"].as_str().map(str::to_owned))
        .flatten();
        let turn_started = turn
            .as_ref()
            .filter(|(id, _)| Some(id) == completed_turn.as_ref())
            .map(|(_, start)| *start);
        let end = turn_end(payload);
        shown_at = Some(recorded);
        shown = Some(RolloutState {
            shown: next,
            recorded: at,
            usage_limit_completion,
            completed_turn,
            turn_started,
            key_turn_answered: key_turn_answered(payload, end.as_ref()),
            began: turn.as_ref().map(|(_, start)| *start),
            done,
            end,
            last_done: None,
            last_limit: None,
        });
    }
    shown.map(|shown| RolloutState {
        last_done,
        last_limit,
        ..shown
    })
}

/// The model and the effort of the turn that the record at `recorded` ended, from the last
/// `turn_context` before it.
fn turn_context(path: &Path, recorded: &str) -> Option<(String, Option<Effort>)> {
    let text = overload::tail(path, TURN_TAIL)?;
    let mut ended = false;
    for line in text.lines().rev() {
        if !line.contains("turn_") && !line.contains("task_") {
            continue;
        }
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = &row["payload"];
        let closes = row["type"] == "event_msg" && turn_end(payload).is_some();
        if !ended {
            ended = closes && row["timestamp"] == recorded;
        } else if row["type"] == "turn_context" {
            let effort = payload["effort"].as_str().and_then(Effort::level);
            return Some((payload["model"].as_str()?.to_owned(), effort));
        } else if closes {
            // The turn before it.
            return None;
        }
    }
    None
}

fn bound_path(state: &Generation) -> Option<PathBuf> {
    if state.binding.session.verification != AdapterVerification::Verified
        || !state.profile.current()
    {
        return None;
    }
    let id = state.binding.session.id.as_deref()?;
    let path = crate::dialogue::codex::find(&state.home.join("sessions"), id).ok()??;
    state.profile.current().then_some(path)
}

fn bound_rollout(state: &Generation) -> Option<RolloutState> {
    let rollout = rollout_state(&bound_path(state)?)?;
    state.profile.current().then_some(rollout)
}

pub(crate) fn completed_turn_started(state: &Generation, id: &str) -> Option<i64> {
    let rollout = bound_rollout(state)?;
    (rollout.completed_turn.as_deref() == Some(id))
        .then_some(rollout.turn_started)
        .flatten()
}

/// When the last turn in the record began; `None` when the record does not show it.
pub(crate) fn turn_began(state: &Generation) -> Option<i64> {
    bound_rollout(state)?.began
}

/// When the generation's own process reported the session. The rollout is the session's, so an
/// earlier record in it belongs to an earlier generation.
fn bound_at(state: &Generation) -> Option<i64> {
    let at = state.binding.session.bound_at.as_ref()?.as_deref()?;
    parse_limit_timestamp(at)
}

/// A saved turn end belongs to this generation only if it follows its binding.
pub(crate) fn own_turn_ended_at(state: &Generation) -> Option<i64> {
    let bound = bound_at(state)?;
    state
        .turn
        .end
        .as_ref()
        .map(|end| end.at)
        .filter(|at| *at >= bound)
}

/// A dated stop of this generation, also if only a token_count reported it.
pub(crate) fn own_limit_ended_at(state: &Generation) -> Option<i64> {
    let bound = bound_at(state)?;
    state.ended_at_limit_since.filter(|since| {
        state.ended_in == Some(AdapterState::AtLimit)
            && *since >= bound
            && state
                .carried_limit
                .as_ref()
                .is_none_or(|carry| carry.since != *since)
    })
}

/// Whether the last turn is known to have ended by itself in this generation; `None` when the
/// generation reported no session: Codex does so with the first message, so it saw no turn. The
/// rollout outlives the process, so this also answers for an ended generation.
pub(crate) fn last_turn_done(state: &Generation) -> Option<bool> {
    if state.binding.session.verification != AdapterVerification::Verified {
        return None;
    }
    let own_end = bound_rollout(state)
        .filter(|rollout| rollout.done)
        .zip(bound_at(state));
    Some(own_end.is_some_and(|(rollout, bound)| {
        parse_limit_timestamp(&rollout.recorded).is_some_and(|recorded| recorded >= bound)
    }))
}

/// A turn begun by this generation after the launch line, using only its part of the rollout.
/// A shutdown's interrupted turn is still unfinished work.
pub(crate) fn cut_turn_after(state: &Generation, sent_at: i64) -> bool {
    if state.binding.state != AdapterState::Ended {
        return false;
    }
    let cut =
        || {
            let bound = bound_at(state)?;
            let ended = parse_limit_timestamp(&state.binding.state_since)?;
            let rollout = rollout_state_through(&bound_path(state)?, ended)?;
            let began = rollout.began?;
            Some(
                began > bound.max(sent_at)
                    && (rollout.shown == AdapterState::Running
                        || matches!(rollout.end, Some((TurnOutcome::Interrupted, _))))
                    && state.turn.end.as_ref().is_none_or(|end| {
                        end.at < began || end.outcome == TurnOutcome::Interrupted
                    }),
            )
        };
    cut() == Some(true)
}

pub(crate) fn running_now(state: &Generation) -> bool {
    bound_rollout(state).is_some_and(|rollout| rollout.shown == AdapterState::Running)
}

/// The move reads the latest bound record again, even if the display has yet to catch up.
/// A resumed generation cannot use the completion of an earlier generation.
pub(crate) fn idle_at_limit(
    state: &Generation,
    last_write: Option<i64>,
    at: i64,
) -> Result<(), &'static str> {
    limit_prompt_at(state, last_write, at).map(drop)
}

pub(crate) fn limit_prompt_at(
    state: &Generation,
    last_write: Option<i64>,
    at: i64,
) -> Result<i64, &'static str> {
    if state.binding.session.verification != AdapterVerification::Verified {
        return Err("no_session_id");
    }
    let rollout = bound_rollout(state).ok_or("not_at_limit")?;
    let recorded = parse_limit_timestamp(&rollout.recorded).ok_or("not_at_limit")?;
    if rollout.shown == AdapterState::Running
        || (state.binding.state == AdapterState::WaitingApproval
            && rollout.recorded <= state.binding.state_since)
    {
        return Err("not_idle");
    }
    let bound_at = bound_at(state).ok_or("no_session_id")?;
    if !rollout.usage_limit_completion || recorded < bound_at || recorded > at {
        return Err("not_at_limit");
    }
    if last_write.is_some_and(|write| write >= recorded) {
        return Err("not_idle");
    }
    Ok(recorded)
}

/// Shows Codex's startup question about hooks as waiting for the person. No hook runs before the
/// answer, so Codex's own record of the dialog is the only sign of it.
pub(crate) fn follow_hook_review(state: &mut Generation, open: Option<bool>, at: i64) {
    if state.binding.client != AccountClient::Codex
        || state.binding.session.verification != AdapterVerification::Pending
    {
        return;
    }
    match (open, state.binding.state) {
        (Some(true), AdapterState::Starting | AdapterState::Unknown | AdapterState::AtLimit) => {
            state.state(AdapterState::WaitingApproval, at);
        }
        (Some(false), AdapterState::WaitingApproval) => {
            state.state(AdapterState::Unknown, at);
            state.takes_up_limit(at);
        }
        _ => {}
    }
}

/// The display state of a verified Codex binding from its bound session's rollout (adapters.md
/// 6.3). An approval shown by the bound session's hook stays until a later record of that rollout.
/// Returns a turn start after binding for launch confirmation and any linked-key turn completion.
pub(crate) fn follow_rollout(state: &mut Generation, at: i64) -> (Option<i64>, Option<KeyTurn>) {
    if state.binding.client != AccountClient::Codex || state.binding.state == AdapterState::Ended {
        return (None, None);
    }
    let Some(rollout) = bound_rollout(state) else {
        return (None, None);
    };
    // A start timestamp equal to the binding cannot establish which happened first.
    let began = rollout
        .began
        .filter(|began| bound_at(state).is_some_and(|bound| *began > bound) && *began <= at);
    let key_turn = apply_rollout(state, &rollout, at, began);
    (began, key_turn)
}

/// Applies the rollout and returns the linked-key turn it completed, for a turn that began at
/// `began`.
fn apply_rollout(
    state: &mut Generation,
    rollout: &RolloutState,
    at: i64,
    began: Option<i64>,
) -> Option<KeyTurn> {
    let bound = bound_at(state);
    if let Some(done) = rollout
        .last_done
        .filter(|done| bound.is_some_and(|bound| *done >= bound))
    {
        state.turn.remember_done(done);
    }
    let limit = rollout.last_limit.filter(|since| {
        bound.is_some_and(|bound| *since >= bound)
            && *since <= at
            && state.ended_well_at().is_none_or(|done| done <= *since)
    });
    let mut key_turn = None;
    if follows_rollout(state, rollout) {
        let stood_at_carry = state.carried().is_some();
        let carry = state.carried_limit.as_ref();
        let recorded = parse_limit_timestamp(&rollout.recorded);
        let already_at_limit = state.binding.state == AdapterState::AtLimit;
        if rollout.shown == AdapterState::AtLimit && limit.is_none()
            || (carry.is_some() || already_at_limit)
                && bound.is_none_or(|bound| recorded.is_none_or(|at| at < bound))
            || already_at_limit
                && recorded
                    .zip(parse_limit_timestamp(&state.binding.state_since))
                    .is_some_and(|(recorded, since)| recorded < since)
        {
            return None;
        }
        let carried = carry.is_some();
        let since = carry
            .filter(|one| one.resets_at.is_none())
            .map(|one| one.since);
        let previous_end = own_turn_ended_at(state);
        follow_turn(state, rollout);
        if state.uses_owned_key
            && let Some(answered) = rollout.key_turn_answered
            && let Some(id) = rollout
                .completed_turn
                .as_ref()
                .and_then(|id| Uuid::parse_str(id).ok())
            && let Some(started) = rollout.turn_started.filter(|start| Some(*start) == began)
            && let Some(ended) =
                parse_limit_timestamp(&rollout.recorded).filter(|end| *end >= started && *end <= at)
        {
            key_turn = Some(KeyTurn {
                id,
                started,
                ended,
                answered,
            });
        }
        let clears = carried
            && since.is_none_or(|since| {
                state.ended_well_at().is_some_and(|at| at > since) || limit.is_some()
            });
        if clears {
            state.carried_limit = None;
        }
        if state.carried_limit.is_some() && rollout.shown == AdapterState::WaitingInput {
            if !stood_at_carry {
                state.takes_up_limit(at);
            }
            return key_turn;
        }
        let shown_limit = limit.filter(|_| rollout.shown == AdapterState::AtLimit);
        let shown_at = shown_limit.unwrap_or(at);
        if clears || stood_at_carry {
            state.binding.limit = None;
            state.binding.state_since = crate::supervisor::timestamp(shown_at);
        }
        if clears || stood_at_carry || rollout.shown != state.binding.state {
            state.state(rollout.shown, shown_at);
        } else if let Some(since) = shown_limit
            && let Some(began) = rollout.began
            && previous_end.is_none_or(|end| end < began)
            && parse_limit_timestamp(&state.binding.state_since)
                .is_some_and(|old| old < began && began <= since)
        {
            // The start of an already recorded turn cannot make its stop new again.
            state.binding.state_since = crate::supervisor::timestamp(since);
        }
        if stood_at_carry {
            // The generation before it keeps that stop.
            state.forgets_left_limit();
        }
    }
    if let Some(since) = limit
        && state.binding.state != AdapterState::AtLimit
    {
        state.remember_left_limit(since);
    }
    key_turn
}

fn follows_rollout(state: &Generation, rollout: &RolloutState) -> bool {
    state.binding.state != AdapterState::WaitingApproval
        || rollout.recorded > state.binding.state_since
}

/// Reconciles the final rollout before the generation's limit and turn end are saved.
pub(crate) fn read_turn(state: &mut Generation, through: i64) {
    if state.binding.client == AccountClient::Codex
        && state.binding.state != AdapterState::Ended
        && let Some(path) = bound_path(state)
        && let Some(rollout) = rollout_state_through(&path, through)
        && let Some(recorded) = parse_limit_timestamp(&rollout.recorded)
        && bound_at(state).is_some_and(|bound| recorded >= bound)
        && state.profile.current()
    {
        apply_rollout(state, &rollout, recorded, None);
    }
}

/// The end of the last turn, from a record of this generation: Codex names no background work, so
/// its processes decide.
fn follow_turn(state: &mut Generation, rollout: &RolloutState) {
    let Some(recorded) = parse_limit_timestamp(&rollout.recorded) else {
        return;
    };
    if bound_at(state).is_none_or(|bound| recorded < bound) {
        return;
    }
    match &rollout.end {
        Some((outcome, code)) => {
            if state.turn.end.as_ref().is_none_or(|end| end.at != recorded) {
                state
                    .turn
                    .ended(recorded, *outcome, code.as_deref(), Named::default());
                if code.as_deref() == Some(SERVER_OVERLOADED)
                    && let Some(path) = bound_path(state)
                    && let Some((model, effort)) = turn_context(&path, &rollout.recorded)
                    && state.profile.current()
                {
                    state.overloaded(Overload {
                        model,
                        effort,
                        at: recorded,
                    });
                }
            }
        }
        None if rollout.shown == AdapterState::Running => state.turn.began(),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;
    use crate::wire::{
        accounts::AccountClient,
        agents::{AdapterBinding, AdapterNote, AdapterSession, AdapterVerification},
    };

    fn generation() -> Generation {
        let binding = AdapterBinding {
            role_id: "019c0000-0000-7000-8000-000000000004".into(),
            client: AccountClient::Codex,
            session_mode: AdapterSessionMode::New,
            model: None,
            effort: None,
            session: AdapterSession {
                client: AccountClient::Codex,
                id: None,
                bound_by: None,
                verification: AdapterVerification::Pending,
                resumable: false,
                bound_at: None,
            },
            state: AdapterState::Starting,
            state_since: "2026-01-01T00:00:00.000Z".into(),
            idle_confirmed_at: None,
            limit: None,
            last_error: None,
            usage: None,
            notes: vec![AdapterNote::SessionPending],
            gate_stop: None,
            profile: None,
        };
        Generation::new_unbound(binding, 1, PathBuf::from("/fixture/codex"))
    }

    fn report(source: AdapterReportSource, event: Option<&str>, payload: Value) -> ReportArgs {
        ReportArgs {
            terminal_id: "019c0000-0000-7000-8000-000000000002".into(),
            generation: 1,
            source,
            event: event.map(str::to_owned),
            payload: payload.as_object().unwrap().clone(),
            truncated: false,
            payload_bytes: 2,
            host: None,
        }
    }

    #[test]
    fn the_first_startup_binds_and_approvals_show() {
        let mut state = generation();
        let resume = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-0", "source": "resume"}),
        );
        assert!(!observe(&mut state, &resume, 1));
        let start = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "startup"}),
        );
        assert!(observe(&mut state, &start, 2));
        assert_eq!(state.binding.session.id.as_deref(), Some("s-1"));
        assert_eq!(
            state.binding.session.verification,
            AdapterVerification::Verified
        );
        assert!(!state.binding.notes.contains(&AdapterNote::SessionPending));
        assert_eq!(state.binding.state, AdapterState::WaitingInput);

        // A second startup (a `/new` in the same process) does not rebind.
        // A resume of the bound session keeps the binding.
        let resumed = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "resume"}),
        );
        assert!(!observe(&mut state, &resumed, 3));
        assert_eq!(
            state.binding.session.verification,
            AdapterVerification::Verified
        );

        // An approval of another session shows nothing; the bound session's does.
        let other = report(
            AdapterReportSource::CodexHook,
            Some("PermissionRequest"),
            json!({"session_id": "s-9"}),
        );
        assert!(!observe(&mut state, &other, 4));
        let ask = report(
            AdapterReportSource::CodexHook,
            Some("PermissionRequest"),
            json!({"session_id": "s-1"}),
        );
        assert!(observe(&mut state, &ask, 5));
        assert_eq!(state.binding.state, AdapterState::WaitingApproval);
        // A notification never changes the state (adapters.md 6.3).
        let done = report(
            AdapterReportSource::CodexNotify,
            None,
            json!({"type": "agent-turn-complete"}),
        );
        assert!(!observe(&mut state, &done, 6));
    }

    #[test]
    fn the_open_hook_review_waits_for_the_person_until_it_is_answered() {
        let mut state = generation();
        follow_hook_review(&mut state, None, 1);
        assert_eq!(state.binding.state, AdapterState::Starting);
        follow_hook_review(&mut state, Some(true), 2);
        assert_eq!(state.binding.state, AdapterState::WaitingApproval);
        // Answered, and nothing has reported yet: approved or not is read elsewhere.
        follow_hook_review(&mut state, Some(false), 3);
        assert_eq!(state.binding.state, AdapterState::Unknown);
        assert_eq!(
            state.binding.session.verification,
            AdapterVerification::Pending
        );

        // The first message can bind the session before the closed dialog was read.
        follow_hook_review(&mut state, Some(true), 4);
        let start = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "startup"}),
        );
        assert!(observe(&mut state, &start, 5));
        assert_eq!(state.binding.state, AdapterState::WaitingInput);
        // A bound session's state comes from its hooks and its rollout.
        follow_hook_review(&mut state, Some(true), 6);
        assert_eq!(state.binding.state, AdapterState::WaitingInput);
    }

    fn resumes_a_carried_limit(home: &std::path::Path, bound: i64) -> Generation {
        let mut state = generation();
        state.home = home.to_path_buf();
        state.generation = 2;
        state.binding.session_mode = AdapterSessionMode::Resume;
        state.binding.session.id = Some("s-1".into());
        state.carried_limit = Some(crate::claude::CarriedLimit {
            generation: 1,
            since: bound - 10_000,
            resets_at: Some(bound - 1_000),
            by_person: false,
        });
        state.takes_up_limit(bound - 500);
        assert_eq!(state.binding.state, AdapterState::AtLimit);
        state
    }

    fn assert_current_rollout_releases_the_limit(state: &mut Generation, bound: i64) {
        let sessions = state.home.join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let rollout = sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        let meta = json!({"type":"session_meta","payload":{"id":"s-1"}});
        let complete = |at| {
            json!({"type":"event_msg", "timestamp":crate::supervisor::timestamp(at),
                   "payload":{"type":"task_complete"}})
        };
        let old = complete(bound - 1);
        std::fs::write(&rollout, format!("{meta}\n{old}\n")).unwrap();
        follow_rollout(state, bound + 500);
        assert!(state.binding.limit.is_some());
        assert!(state.carried_limit.is_some());

        let current = complete(bound + 600);
        std::fs::write(&rollout, format!("{meta}\n{old}\n{current}\n")).unwrap();
        follow_rollout(state, bound + 700);
        assert_eq!(state.binding.state, AdapterState::WaitingInput);
        assert!(
            state.binding.limit.is_none() && state.carried_limit.is_none(),
            "a current rollout completion must clear both carried limit fields"
        );
    }

    #[test]
    fn a_current_rollout_clears_the_carried_limit_after_startup_hook_review() {
        let home = tempfile::tempdir().unwrap();
        let bound = parse_limit_timestamp("2026-12-11T00:00:01.000Z").unwrap();
        let mut state = resumes_a_carried_limit(home.path(), bound);
        follow_hook_review(&mut state, Some(true), bound - 200);
        assert_eq!(state.binding.state, AdapterState::WaitingApproval);
        assert!(state.binding.limit.is_some());
        assert!(state.carried_limit.is_some());
        let resume = ReportArgs {
            generation: 2,
            ..report(
                AdapterReportSource::CodexHook,
                Some("SessionStart"),
                json!({"session_id":"s-1","source":"resume"}),
            )
        };
        assert!(observe(&mut state, &resume, bound));
        assert_eq!(state.binding.state, AdapterState::WaitingInput);
        assert_current_rollout_releases_the_limit(&mut state, bound);
    }

    #[test]
    fn a_current_rollout_clears_the_carried_limit_after_permission_request() {
        let home = tempfile::tempdir().unwrap();
        let bound = parse_limit_timestamp("2026-12-11T00:00:01.000Z").unwrap();
        let mut state = resumes_a_carried_limit(home.path(), bound);
        let resume = ReportArgs {
            generation: 2,
            ..report(
                AdapterReportSource::CodexHook,
                Some("SessionStart"),
                json!({"session_id":"s-1","source":"resume"}),
            )
        };
        assert!(observe(&mut state, &resume, bound));
        assert_eq!(state.binding.state, AdapterState::AtLimit);
        let ask = ReportArgs {
            generation: 2,
            ..report(
                AdapterReportSource::CodexHook,
                Some("PermissionRequest"),
                json!({"session_id":"s-1"}),
            )
        };
        assert!(observe(&mut state, &ask, bound + 100));
        assert_eq!(state.binding.state, AdapterState::WaitingApproval);
        assert_current_rollout_releases_the_limit(&mut state, bound);
    }

    #[test]
    fn another_session_from_the_admitted_process_unverifies_the_binding() {
        let mut state = generation();
        let start = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "startup"}),
        );
        assert!(observe(&mut state, &start, 1));
        let again = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-2", "source": "startup"}),
        );
        assert!(observe(&mut state, &again, 2));
        assert_ne!(
            state.binding.session.verification,
            AdapterVerification::Verified
        );
        let ask = report(
            AdapterReportSource::CodexHook,
            Some("PermissionRequest"),
            json!({"session_id": "s-1"}),
        );
        assert!(!observe(&mut state, &ask, 3));
    }

    #[test]
    fn the_bound_rollout_sets_the_display_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = generation();
        state.home = dir.path().to_path_buf();
        let start = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "startup"}),
        );
        assert!(observe(&mut state, &start, 1));
        let day = dir.path().join("sessions/2026/12/11");
        std::fs::create_dir_all(&day).unwrap();
        let rollout = day.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        let record = |at: &str, kind: &str| {
            format!(
                "{}\n",
                json!({"timestamp": at, "type": "event_msg", "payload": {"type": kind}})
            )
        };
        // A rollout opens with its `session_meta` line, which names the session.
        let meta = json!({"type": "session_meta", "payload": {"id": "s-1"}});
        std::fs::write(
            &rollout,
            format!(
                "{meta}\n{}",
                record("2026-12-11T00:00:01.000Z", "task_started")
            ),
        )
        .unwrap();
        follow_rollout(&mut state, 2);
        assert_eq!(state.binding.state, AdapterState::Running);
        let mut text = std::fs::read_to_string(&rollout).unwrap();
        text.push_str(&record("2026-12-11T00:00:02.000Z", "task_complete"));
        std::fs::write(&rollout, text).unwrap();
        follow_rollout(&mut state, 3);
        assert_eq!(state.binding.state, AdapterState::WaitingInput);
    }

    /// A done turn is remembered past the next one, which the limit cut. A turn that the limit
    /// cut is none, whatever its closing record says.
    #[test]
    fn only_a_done_turn_ends_well_and_the_next_turn_does_not_hide_it() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let rollout = sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        let at = |second: u32| format!("2026-12-11T00:00:{second:02}.000Z");
        let event = |second: u32, payload: Value| {
            json!({"type": "event_msg", "timestamp": at(second), "payload": payload}).to_string()
        };
        let started = |second| event(second, json!({"type": "task_started"}));
        let complete = |second| event(second, json!({"type": "task_complete"}));
        let reached = |second| {
            let limits = json!({"rate_limit_reached_type": "primary"});
            event(
                second,
                json!({"type": "token_count", "rate_limits": limits}),
            )
        };
        let refused = |second| {
            let error = json!({"codex_error_info": "usage_limit_exceeded"});
            event(second, json!({"type": "task_complete", "error": error}))
        };
        let mut state = generation();
        state.home = dir.path().to_path_buf();
        state.binding.session.id = Some("s-1".into());
        state.binding.session.verification = AdapterVerification::Verified;
        state.binding.session.bound_at = Some(Some(at(0)));
        let mut records =
            vec![json!({"type": "session_meta", "payload": {"id": "s-1"}}).to_string()];
        let mut follows = |more: &[String]| {
            records.extend_from_slice(more);
            std::fs::write(&rollout, format!("{}\n", records.join("\n"))).unwrap();
            follow_rollout(&mut state, parse_limit_timestamp(&at(59)).unwrap());
            state.ended_well_at()
        };
        assert_eq!(follows(&[started(1), refused(2)]), None);
        assert_eq!(follows(&[started(3), reached(4), complete(5)]), None);
        // One look sees a done turn and the next one, which the limit cut.
        let both = [started(6), complete(7), started(8), refused(9)];
        assert_eq!(follows(&both), parse_limit_timestamp(&at(7)));
    }

    #[test]
    fn the_turn_that_a_limit_cut_has_its_start_in_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let event = |at: &str, payload: Value| {
            json!({"type": "event_msg", "timestamp": at, "payload": payload}).to_string()
        };
        let started = event(
            "2026-12-11T00:00:01.000Z",
            json!({"type": "task_started", "turn_id": "turn-1"}),
        );
        let limited = event(
            "2026-12-11T00:00:02.000Z",
            json!({"type": "task_complete", "turn_id": "turn-1",
                   "error": {"codex_error_info": "usage_limit_exceeded"}}),
        );
        let began = |lines: &[&String]| {
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(&path, text).unwrap();
            let state = rollout_state(&path).unwrap();
            assert_eq!(state.shown, AdapterState::AtLimit);
            state.began
        };
        let start = parse_limit_timestamp("2026-12-11T00:00:01.000Z");
        assert_eq!(began(&[&started, &limited]), start);
        assert_eq!(began(&[&limited]), None);
    }

    const CUT_LINE_AT: i64 = 1_797_000_000_010;
    const CUT_END_AT: i64 = CUT_LINE_AT + 10;

    fn cut_rollout(records: &[(i64, &str, &str)]) -> (tempfile::TempDir, Generation, PathBuf) {
        use crate::supervisor::timestamp;

        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let path = sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        let header = json!({"type": "session_meta", "payload": {"id": "s-1"}});
        let mut text = format!("{header}\n");
        for (at, kind, turn) in records {
            let row = json!({"type": "event_msg", "timestamp": timestamp(*at), "payload": {
                "type": kind, "turn_id": turn
            }});
            text.push_str(&format!("{row}\n"));
        }
        std::fs::write(&path, text).unwrap();

        let mut state = generation();
        state.home = dir.path().to_path_buf();
        state.binding.session.id = Some("s-1".into());
        state.binding.session.verification = AdapterVerification::Verified;
        state.binding.session.bound_at = Some(Some(timestamp(CUT_LINE_AT - 5)));
        state.binding.state = AdapterState::Ended;
        state.binding.state_since = timestamp(CUT_END_AT);
        (dir, state, path)
    }

    #[test]
    fn a_codex_turn_still_running_when_the_generation_ended_was_cut() {
        let (_dir, state, _) = cut_rollout(&[(CUT_LINE_AT + 2, "task_started", "own")]);
        assert!(cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn a_codex_turn_interrupted_at_shutdown_was_cut() {
        let (_dir, mut state, _) = cut_rollout(&[
            (CUT_LINE_AT + 2, "task_started", "own"),
            (CUT_END_AT, "turn_aborted", "own"),
        ]);
        state
            .turn
            .ended(CUT_END_AT, TurnOutcome::Interrupted, None, Named::default());
        assert!(cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn a_completed_codex_turn_was_not_cut() {
        let (_dir, state, _) = cut_rollout(&[
            (CUT_LINE_AT + 2, "task_started", "own"),
            (CUT_END_AT - 1, "task_complete", "own"),
        ]);
        assert!(!cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn a_codex_turn_started_before_the_line_was_not_cut_after_it() {
        let (_dir, state, _) = cut_rollout(&[(CUT_LINE_AT - 1, "task_started", "own")]);
        assert!(!cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn a_codex_turn_started_by_the_successor_is_outside_the_ended_generation() {
        let (_dir, state, _) = cut_rollout(&[(CUT_END_AT + 1, "task_started", "successor")]);
        assert!(!cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn a_running_codex_generation_has_no_cut_turn() {
        let (_dir, mut state, _) = cut_rollout(&[(CUT_LINE_AT + 2, "task_started", "own")]);
        state.binding.state = AdapterState::Running;
        assert!(!cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn an_unreadable_codex_rollout_cannot_prove_a_cut_turn() {
        let (_dir, state, path) = cut_rollout(&[(CUT_LINE_AT + 2, "task_started", "own")]);
        std::fs::write(path, b"{\"type\":\"session_meta\"").unwrap();
        assert!(!cut_turn_after(&state, CUT_LINE_AT));
    }

    #[test]
    fn limit_completion_has_to_belong_to_this_generation_and_follow_its_last_input() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = generation();
        state.home = dir.path().to_path_buf();
        let start = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "startup"}),
        );
        let bound = parse_limit_timestamp("2026-12-11T00:00:01.000Z").unwrap();
        assert!(observe(&mut state, &start, bound));
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let rollout = sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        let completion = |at: &str| {
            let meta = json!({"type":"session_meta","payload":{"id":"s-1"}});
            let limit = json!({
                "type":"event_msg","timestamp":at,"payload":{
                    "type":"task_complete","error":{"codex_error_info":"usage_limit_exceeded"},
                },
            });
            std::fs::write(&rollout, format!("{meta}\n{limit}\n")).unwrap();
        };
        completion("2026-12-11T00:00:00.000Z");
        assert_eq!(
            idle_at_limit(&state, None, bound + 2000),
            Err("not_at_limit")
        );
        completion("2026-12-11T00:00:02.000Z");
        assert_eq!(
            idle_at_limit(&state, Some(bound + 500), bound + 2000),
            Ok(())
        );
        assert_eq!(
            idle_at_limit(&state, Some(bound + 1500), bound + 2000),
            Err("not_idle")
        );
        let approval = report(
            AdapterReportSource::CodexHook,
            Some("PermissionRequest"),
            json!({"session_id":"s-1"}),
        );
        assert!(observe(&mut state, &approval, bound + 1500));
        assert_eq!(idle_at_limit(&state, None, bound + 2000), Err("not_idle"));
    }

    #[test]
    fn only_the_expected_resume_hook_confirms_the_target() {
        let session = |id: &str| {
            report(
                AdapterReportSource::CodexHook,
                Some("SessionStart"),
                json!({"session_id":id,"source":"resume"}),
            )
        };
        let resumed = || {
            let mut state = generation();
            state.binding.session_mode = AdapterSessionMode::Resume;
            state.binding.session.id = Some("s-1".into());
            state
        };
        let mut expected = resumed();
        assert!(observe(&mut expected, &session("s-1"), 1));
        assert!(matches!(
            expected.confirmation,
            Some(Confirmation::Confirmed(evidence)) if evidence.source == StartSource::Resume
        ));
        let mut unexpected = resumed();
        assert!(observe(&mut unexpected, &session("s-2"), 1));
        assert!(matches!(
            unexpected.confirmation,
            Some(Confirmation::Mismatch(_))
        ));
        assert_eq!(
            unexpected.binding.session.verification,
            AdapterVerification::Unverified
        );
    }

    #[test]
    fn an_unbound_generation_ignores_approvals_and_completions() {
        let mut state = generation();
        let ask = report(
            AdapterReportSource::CodexHook,
            Some("PermissionRequest"),
            json!({}),
        );
        assert!(!observe(&mut state, &ask, 1));
        let done = report(
            AdapterReportSource::CodexNotify,
            None,
            json!({"type": "agent-turn-complete"}),
        );
        assert!(!observe(&mut state, &done, 2));
        assert_eq!(state.binding.state, AdapterState::Starting);
    }

    #[test]
    fn only_a_turn_that_ended_by_itself_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = generation();
        state.home = dir.path().to_path_buf();
        let start = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "startup"}),
        );
        assert!(observe(&mut state, &start, 1));
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let rollout = sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        // It has begun, and no end of it can be read.
        assert_eq!(last_turn_done(&state), Some(false));
        let limit = json!({"codex_error_info": "usage_limit_exceeded"});
        for (events, done) in [
            (vec![], Some(false)),
            (vec![json!({"type": "task_started"})], Some(false)),
            (
                vec![
                    json!({"type": "task_started"}),
                    json!({"type": "task_complete"}),
                ],
                Some(true),
            ),
            (
                vec![
                    json!({"type": "task_started"}),
                    json!({"type": "turn_aborted"}),
                ],
                Some(false),
            ),
            (
                vec![json!({"type": "task_complete", "error": limit})],
                Some(false),
            ),
            (
                vec![
                    json!({"type": "task_complete"}),
                    json!({"type": "task_started"}),
                ],
                Some(false),
            ),
        ] {
            let mut text = format!(
                "{}\n",
                json!({"type": "session_meta", "payload": {"id": "s-1"}})
            );
            for payload in &events {
                let at = "2026-12-11T00:00:02.000Z";
                let line = json!({"timestamp": at, "type": "event_msg", "payload": payload});
                text.push_str(&format!("{line}\n"));
            }
            std::fs::write(&rollout, text).unwrap();
            assert_eq!(last_turn_done(&state), done, "{events:?}");
        }
    }

    #[test]
    fn a_resumed_generation_does_not_take_the_end_of_an_earlier_one_for_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let rollout = sessions.join("rollout-2026-12-11T00-00-00-s-1.jsonl");
        let meta = json!({"type": "session_meta", "payload": {"id": "s-1"}});
        let end = |at: &str| json!({"timestamp": at, "type": "event_msg", "payload": {"type": "task_complete"}});
        let earlier = end("2026-12-11T00:00:02.000Z");
        std::fs::write(&rollout, format!("{meta}\n{earlier}\n")).unwrap();

        let mut state = generation();
        state.home = dir.path().to_path_buf();
        state.binding.session_mode = AdapterSessionMode::Resume;
        state.binding.session.id = Some("s-1".into());
        assert_eq!(last_turn_done(&state), None, "it has reported nothing");
        let resumed = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-1", "source": "resume"}),
        );
        let bound = parse_limit_timestamp("2026-12-11T00:01:00.000Z").unwrap();
        assert!(observe(&mut state, &resumed, bound));
        assert_eq!(last_turn_done(&state), Some(false));
        let own = end("2026-12-11T00:01:05.000Z");
        std::fs::write(&rollout, format!("{meta}\n{earlier}\n{own}\n")).unwrap();
        assert_eq!(last_turn_done(&state), Some(true));
    }
}
