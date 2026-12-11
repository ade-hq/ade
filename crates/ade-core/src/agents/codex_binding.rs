//! homes.md 3.3: a Codex generation's own hook reports, already admitted by the native-process
//! check, bind its new session and show approvals (adapters.md 5.2 and 6.3 as 3.3 amends them).

use serde_json::Value;

use super::claude::Generation;
use crate::wire::agents::{
    AdapterBoundBy, AdapterReportSource, AdapterSessionMode, AdapterState, ReportArgs,
};

/// Applies an admitted Codex report to the generation; `true` when the binding changed.
pub(crate) fn observe(state: &mut Generation, report: &ReportArgs, at: i64) -> bool {
    if report.truncated || state.binding.state == AdapterState::Ended {
        return false;
    }
    let before = state.binding.clone();
    let text = |name: &str| report.payload.get(name).and_then(Value::as_str);
    let bound = state.binding.session.id.is_some();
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
        (AdapterReportSource::CodexHook, Some("PermissionRequest")) if bound => {
            state.state(AdapterState::WaitingApproval, at);
        }
        (AdapterReportSource::CodexNotify, _)
            if bound && text("type") == Some("agent-turn-complete") =>
        {
            state.state(AdapterState::WaitingInput, at);
        }
        _ => {}
    }
    state.binding != before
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
        let again = report(
            AdapterReportSource::CodexHook,
            Some("SessionStart"),
            json!({"session_id": "s-2", "source": "startup"}),
        );
        assert!(!observe(&mut state, &again, 3));
        assert_eq!(state.binding.session.id.as_deref(), Some("s-1"));

        let ask = report(
            AdapterReportSource::CodexHook,
            Some("PermissionRequest"),
            json!({}),
        );
        assert!(observe(&mut state, &ask, 4));
        assert_eq!(state.binding.state, AdapterState::WaitingApproval);
        let done = report(
            AdapterReportSource::CodexNotify,
            None,
            json!({"type": "agent-turn-complete"}),
        );
        assert!(observe(&mut state, &done, 5));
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
