//! homes.md 3.3: a Codex generation's own hook reports, already admitted by the native-process
//! check, bind its new session and show approvals (adapters.md 5.2 and 6.3 as 3.3 amends them).

use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde_json::Value;

use super::claude::Generation;
use crate::wire::{
    accounts::AccountClient,
    agents::{
        AdapterBoundBy, AdapterReportSource, AdapterSessionMode, AdapterState, AdapterVerification,
        ReportArgs,
    },
};

/// How much of the end of a rollout the display state reads.
const TAIL: u64 = 256 * 1024;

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
                if state.binding.state == AdapterState::Starting {
                    state.state(AdapterState::WaitingInput, at);
                }
            }
        }
        // homes.md 3.3: a resume binds when the admitted process reports the expected id.
        (AdapterReportSource::CodexHook, Some("SessionStart"))
            if state.binding.session_mode == AdapterSessionMode::Resume
                && state.binding.session.verification == AdapterVerification::Pending
                && same_session
                && text("source") == Some("resume") =>
        {
            if let Some(id) = bound_id.as_deref() {
                state.bind(id, AdapterBoundBy::Launch, at);
                if state.binding.state == AdapterState::Starting {
                    state.state(AdapterState::WaitingInput, at);
                }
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

/// The display state the bound session's rollout shows (adapters.md 6.3), with the timestamp of
/// the record that set it.
fn rollout_state(path: &Path) -> Option<(AdapterState, String)> {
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
    let mut limited = false;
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
        let payload = record.get("payload");
        let next = match payload.and_then(|payload| payload.get("type")?.as_str()) {
            Some("task_started" | "turn_started") => {
                limited = false;
                AdapterState::Running
            }
            Some("task_complete" | "turn_complete") if limited => AdapterState::AtLimit,
            Some("task_complete" | "turn_complete" | "turn_aborted") => AdapterState::WaitingInput,
            Some("token_count")
                if payload
                    .and_then(|payload| payload.pointer("/rate_limits/rate_limit_reached_type"))
                    .is_some_and(|reached| !reached.is_null()) =>
            {
                limited = true;
                AdapterState::AtLimit
            }
            _ => continue,
        };
        shown = Some((next, at));
    }
    shown
}

/// The display state of a verified Codex binding from its bound session's rollout (adapters.md
/// 6.3). An approval shown by the bound session's hook stays until a later record of that rollout.
pub(crate) fn follow_rollout(state: &mut Generation, at: i64) {
    if state.binding.client != AccountClient::Codex
        || state.binding.session.verification != AdapterVerification::Verified
        || state.binding.state == AdapterState::Ended
    {
        return;
    }
    let Some(id) = state.binding.session.id.clone() else {
        return;
    };
    let Ok(Some(path)) = crate::dialogue::codex::find(&state.home.join("sessions"), &id) else {
        return;
    };
    let Some((shown, recorded)) = rollout_state(&path) else {
        return;
    };
    if shown == state.binding.state
        || (state.binding.state == AdapterState::WaitingApproval
            && recorded <= state.binding.state_since)
    {
        return;
    }
    state.state(shown, at);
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
}
