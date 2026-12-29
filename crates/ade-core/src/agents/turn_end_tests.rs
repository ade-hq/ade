//! Each client's own words for the end of a turn, read into the one common value (tasks.md 2.4).
//! The Claude Code fields are shaped as recorded with 2.1.357, the others as the vendor's source
//! or documentation has them; the values are invented.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Named, OwnWork, TaskKind, Turn, TurnOutcome, holds_until, only_event_wait};
use crate::{
    agents::{
        claude::{Generation, LaunchedGeneration},
        codex_binding,
    },
    ipc::object,
    pick::Effort,
    supervisor::timestamp,
    wire::{
        accounts::parse_limit_timestamp,
        agents::{
            AccountClient, AdapterBinding, AdapterReportSource, AdapterSession, AdapterSessionMode,
            AdapterState, AdapterVerification, ReportArgs,
        },
    },
};

const AT: i64 = 1_797_000_000_000;
const SESSION: &str = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";

fn generation(client: AccountClient, home: &Path) -> Generation {
    let antigravity = client == AccountClient::Antigravity;
    Generation::launched(LaunchedGeneration {
        binding: AdapterBinding {
            role_id: "01a254bc-f780-7009-8009-5eed00000009".into(),
            client,
            session_mode: AdapterSessionMode::New,
            model: None,
            effort: None,
            session: AdapterSession {
                client,
                id: (!antigravity).then(|| SESSION.into()),
                bound_by: None,
                verification: AdapterVerification::Pending,
                resumable: false,
                bound_at: None,
            },
            state: AdapterState::Starting,
            state_since: timestamp(AT),
            idle_confirmed_at: None,
            limit: None,
            last_error: None,
            usage: None,
            notes: Vec::new(),
            gate_stop: None,
            profile: None,
        },
        generation: 1,
        home: home.into(),
        previous: None,
        prompt_passed: false,
        reports_enabled: true,
    })
}

struct Agent {
    state: Generation,
    source: AdapterReportSource,
}

impl Agent {
    /// A session that its client has confirmed and that has had no turn.
    fn start(client: AccountClient, home: &Path) -> Self {
        let source = match client {
            AccountClient::QwenCode => AdapterReportSource::QwenHook,
            AccountClient::Antigravity => AdapterReportSource::AntigravityHook,
            _ => AdapterReportSource::ClaudeHook,
        };
        let mut agent = Self {
            state: generation(client, home),
            source,
        };
        let start = json!({"source": "startup", "transcript_path": record_path(home)});
        assert!(agent.report("SessionStart", start, AT));
        agent
    }

    fn report(&mut self, event: &str, payload: Value, at: i64) -> bool {
        self.send(event, payload, at, false)
    }

    fn send(&mut self, event: &str, mut payload: Value, at: i64, truncated: bool) -> bool {
        if !truncated {
            payload["session_id"] = json!(SESSION);
            payload["conversationId"] = json!(SESSION);
            payload["rootConversationId"] = json!(SESSION);
        }
        let report = ReportArgs {
            terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
            generation: 1,
            source: self.source,
            event: Some(event.into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated,
            host: None,
        };
        self.state.report(&report, at)
    }

    fn outcome(&self) -> Option<(TurnOutcome, Option<&str>)> {
        let end = self.state.turn.end.as_ref()?;
        Some((end.outcome, end.code.as_deref()))
    }
}

fn record_path(home: &Path) -> PathBuf {
    home.join("projects/shop").join(format!("{SESSION}.jsonl"))
}

fn write_record(home: &Path, rows: &[Value]) {
    let path = record_path(home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lines: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(path, lines).unwrap();
}

fn shell(id: &str, command: &str) -> Value {
    json!({"id": id, "type": "shell", "status": "running", "description": "Wait", "command": command})
}

#[test]
fn claude_names_its_background_work_or_that_there_is_none() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    assert_eq!(agent.state.turn.own_work(), OwnWork::Unknown, "no turn yet");
    let build = shell("b1", "npm run build");
    let wait = shell("w1", "ade --session rec --project demo event wait");
    let cron = json!({"id": "c1", "recurring": false, "next_fire_at": AT + 60_000});
    for (tasks, crons, work, kinds) in [
        (Some(json!([])), Some(json!([])), OwnWork::Nothing, vec![]),
        (
            Some(json!([build, wait])),
            Some(json!([])),
            OwnWork::GoesOn,
            vec![TaskKind::Command, TaskKind::EventWait],
        ),
        // A kind that this version does not know is still work.
        (
            Some(json!([{"id": "x1", "type": "dream", "status": "running"}])),
            Some(json!([])),
            OwnWork::GoesOn,
            vec![TaskKind::Other],
        ),
        (
            Some(json!([])),
            Some(json!([cron])),
            OwnWork::GoesOn,
            vec![],
        ),
        // An older client, or one whose registry could not be reached.
        (None, None, OwnWork::Unknown, vec![]),
        (Some(json!([])), None, OwnWork::Unknown, vec![]),
    ] {
        agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT);
        assert_eq!(agent.outcome(), None, "a turn runs");
        let mut stop = json!({});
        for (key, list) in [("background_tasks", &tasks), ("session_crons", &crons)] {
            if let Some(list) = list {
                stop[key] = list.clone();
            }
        }
        agent.report("Stop", stop, AT + 1);
        assert_eq!(agent.outcome(), Some((TurnOutcome::Done, None)));
        assert_eq!(agent.state.turn.own_work(), work, "{tasks:?} {crons:?}");
        let named = &agent.state.turn.named;
        let seen: Vec<_> = named.tasks.iter().map(|task| task.kind).collect();
        assert_eq!(seen, kinds);
        assert_eq!(
            agent.state.turn.asks_processes(),
            work == OwnWork::Unknown,
            "the client's word is enough"
        );
        // The command can hold a secret, so it is not stored.
        let stored = serde_json::to_string(&agent.state.turn).unwrap();
        assert!(!stored.contains("npm run"), "{stored}");
    }
}

#[test]
fn a_command_keeps_the_time_it_was_first_named_and_a_cut_report_says_nothing() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    let stop = |ids: &[&str]| {
        let tasks: Vec<_> = ids.iter().map(|id| shell(id, "npm test")).collect();
        json!({"background_tasks": tasks, "session_crons": []})
    };
    let since = |agent: &Agent| -> Vec<i64> {
        let tasks = &agent.state.turn.named.tasks;
        tasks.iter().map(|task| task.since).collect()
    };
    agent.report("Stop", stop(&["b1"]), AT + 1);
    agent.report("UserPromptSubmit", json!({"prompt": "And?"}), AT + 2);
    agent.report("Stop", stop(&["b2", "b1"]), AT + 3);
    assert_eq!(since(&agent), [AT + 3, AT + 1]);

    // The last message was too long for a report: the turn is over, and nothing more is known.
    agent.report("UserPromptSubmit", json!({"prompt": "And?"}), AT + 4);
    agent.send("Stop", json!({}), AT + 5, true);
    assert_eq!(agent.outcome(), Some((TurnOutcome::Done, None)));
    assert_eq!(agent.state.turn.own_work(), OwnWork::Unknown);
}

#[test]
fn a_turn_without_lists_keeps_when_a_task_was_first_named_and_not_the_task() {
    let root = tempfile::tempdir().unwrap();
    let named = |ids: &[&str]| {
        let tasks: Vec<_> = ids.iter().map(|id| shell(id, "npm test")).collect();
        json!({"background_tasks": tasks, "session_crons": []})
    };
    for (event, payload, cut) in [
        ("StopFailure", json!({"error": "server_error"}), false),
        ("Interrupt", json!({"source": "user"}), false),
        ("Stop", json!({}), true),
    ] {
        let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
        agent.report("Stop", named(&["b1"]), AT + 1);
        agent.report("UserPromptSubmit", json!({"prompt": "And?"}), AT + 2);
        agent.send(event, payload, AT + 3, cut);
        assert!(agent.outcome().is_some(), "{event}");
        assert_eq!(agent.state.turn.own_work(), OwnWork::Unknown, "{event}");
        assert!(agent.state.turn.asks_processes(), "{event}");

        agent.report("UserPromptSubmit", json!({"prompt": "And?"}), AT + 4);
        agent.report("Stop", named(&["b1"]), AT + 5);
        assert_eq!(agent.state.turn.named.tasks[0].since, AT + 1, "{event}");

        // A list without it ends it.
        agent.report("Stop", named(&[]), AT + 6);
        assert_eq!(agent.state.turn.own_work(), OwnWork::Nothing);
        agent.report("Stop", named(&["b1"]), AT + 7);
        assert_eq!(agent.state.turn.named.tasks[0].since, AT + 7, "{event}");
    }
}

#[test]
fn each_command_holds_a_stop_for_an_hour_of_its_own_and_a_wait_for_mail_never() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    let wait = shell("w1", "ade event wait");
    let cron = json!({"id": "c1", "recurring": true, "next_fire_at": AT + 60_000});
    let (server, checks) = (shell("b1", "npm run dev"), shell("b2", "gh run watch 1"));
    let watcher = json!({"id": "m1", "type": "monitor", "status": "running"});
    for (at, tasks, crons, since) in [
        (1, vec![], vec![], None),
        (2, vec![wait.clone()], vec![], None),
        (3, vec![], vec![cron], None),
        (4, vec![server.clone(), wait], vec![], Some(4)),
        // The later one has an hour of its own, and without it the first one's goes on.
        (5, vec![server.clone(), checks], vec![], Some(5)),
        (6, vec![server], vec![], Some(4)),
        (7, vec![watcher], vec![], Some(7)),
    ] {
        agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT + at);
        let turn = &agent.state.turn;
        assert_eq!(turn.work_since(OwnWork::GoesOn), None, "a turn runs");
        let stop = json!({"background_tasks": tasks, "session_crons": crons});
        agent.report("Stop", stop, AT + at);
        let since = since.map(|since| AT + since);
        assert_eq!(agent.state.turn.work_since(OwnWork::Unknown), since, "{at}");
    }

    // The client names nothing after Escape: the tab's processes count from the end of the turn.
    agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT + 8);
    agent.report("Interrupt", json!({"source": "user"}), AT + 9);
    for (left, since) in [
        (OwnWork::GoesOn, Some(AT + 9)),
        (OwnWork::Nothing, None),
        (OwnWork::Unknown, None),
    ] {
        assert_eq!(agent.state.turn.work_since(left), since, "{left:?}");
    }

    let hour = 3_600_000;
    assert_eq!(holds_until(AT, AT + hour - 1), Some(AT + hour));
    assert_eq!(holds_until(AT, AT + hour), None);
}

#[test]
fn a_tool_or_a_request_after_the_end_takes_it_back() {
    let root = tempfile::tempdir().unwrap();
    for client in [AccountClient::ClaudeCode, AccountClient::QwenCode] {
        let mut agent = Agent::start(client, root.path());
        for event in ["PostToolUse", "PermissionRequest", "UserPromptSubmit"] {
            let empty = json!({"background_tasks": [], "session_crons": []});
            agent.report("Stop", empty, AT + 1);
            assert!(agent.outcome().is_some());
            agent.report(event, json!({"tool_name": "Bash"}), AT + 2);
            assert_eq!(agent.outcome(), None, "{client:?} {event}");
            assert_eq!(agent.state.turn.own_work(), OwnWork::Unknown);
        }
    }
}

#[test]
fn a_cut_or_failed_claude_turn_has_its_code_and_no_lists() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    let fail = |code: &str| ("StopFailure", json!({"error": code}));
    for ((event, payload), expected) in [
        (
            fail("server_error"),
            (TurnOutcome::Failed, Some("server_error")),
        ),
        (
            fail("authentication_failed"),
            (TurnOutcome::SignedOut, Some("authentication_failed")),
        ),
        (
            fail("rate_limit"),
            (TurnOutcome::Failed, Some("rate_limit")),
        ),
        (("StopFailure", json!({})), (TurnOutcome::Failed, None)),
        (
            ("Interrupt", json!({"source": "user", "reason": "stop"})),
            (TurnOutcome::Interrupted, None),
        ),
    ] {
        // The turn before named nothing, which says nothing about this one.
        let empty = json!({"background_tasks": [], "session_crons": []});
        agent.report("Stop", empty, AT);
        agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT + 1);
        agent.report(event, payload, AT + 2);
        assert_eq!(agent.outcome(), Some(expected));
        assert_eq!(agent.state.turn.own_work(), OwnWork::Unknown);
        assert!(agent.state.turn.asks_processes());
    }
}

#[test]
fn a_claude_refusal_is_told_by_the_record_since_the_prompt() {
    let refusal = |at: i64, category: Value| {
        json!({"type": "system", "subtype": "model_refusal_no_fallback",
            "timestamp": timestamp(at), "apiRefusalCategory": category})
    };
    let bad_request = Some((TurnOutcome::Failed, Some("invalid_request")));
    for (rows, expected) in [
        (
            vec![refusal(AT + 20, json!("cyber"))],
            Some((TurnOutcome::Refused, Some("cyber"))),
        ),
        // A category is not needed.
        (
            vec![refusal(AT + 20, Value::Null)],
            Some((TurnOutcome::Refused, None)),
        ),
        // An earlier turn's refusal, or none at all: a bad request like any other.
        (vec![refusal(AT + 5, json!("cyber"))], bad_request),
        (
            vec![json!({"type": "assistant", "timestamp": timestamp(AT + 20),
                "message": {"stop_reason": "refusal"}})],
            bad_request,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
        agent.report("UserPromptSubmit", json!({"prompt": "Review it"}), AT + 10);
        agent.report("StopFailure", json!({"error": "invalid_request"}), AT + 30);
        // The record can come after the hook.
        agent.state.find_refusal(AT + 40);
        assert_eq!(agent.outcome(), bad_request);
        write_record(root.path(), &rows);
        agent.state.find_refusal(AT + 50);
        assert_eq!(agent.outcome(), expected, "{rows:?}");
    }
    // A refused answer in a turn that then ended well is none.
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    write_record(root.path(), &[refusal(AT + 20, json!("cyber"))]);
    agent.report("UserPromptSubmit", json!({"prompt": "Review it"}), AT + 10);
    agent.report("Stop", json!({}), AT + 30);
    agent.state.find_refusal(AT + 40);
    assert_eq!(agent.outcome(), Some((TurnOutcome::Done, None)));
}

/// The core was not running, or the client wrote late: only the live looks stop after a minute.
#[test]
fn a_refusal_is_read_as_the_generation_ends_however_late_that_is() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    agent.report("UserPromptSubmit", json!({"prompt": "Review it"}), AT + 10);
    agent.report("StopFailure", json!({"error": "invalid_request"}), AT + 30);
    let refused = json!({"type": "system", "subtype": "model_refusal_no_fallback",
        "timestamp": timestamp(AT + 20), "apiRefusalCategory": "cyber"});
    write_record(root.path(), &[refused]);
    agent.state.find_refusal(AT + 30 + 60_001);
    let bad_request = Some((TurnOutcome::Failed, Some("invalid_request")));
    assert_eq!(agent.outcome(), bad_request);
    agent.state.read_turn_end();
    assert_eq!(agent.outcome(), Some((TurnOutcome::Refused, Some("cyber"))));
    assert_eq!(agent.state.turn.end.as_ref().unwrap().at, AT + 30);
}

#[test]
fn qwen_names_subagents_and_jobs_and_empty_lists_prove_nothing() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::QwenCode, root.path());
    let subagent = |status: &str| json!([{"id": "a1", "status": status, "agent_type": "explore"}]);
    let job = |enabled: bool| json!([{"id": "j1", "enabled": enabled, "next_run": "2026-12-23T12:00:00.000Z"}]);
    for (tasks, crons, work) in [
        (json!([]), json!([]), OwnWork::Unknown),
        (subagent("running"), json!([]), OwnWork::GoesOn),
        (subagent("paused"), json!([]), OwnWork::GoesOn),
        // The list keeps those that have finished.
        (subagent("completed"), json!([]), OwnWork::Unknown),
        (json!([]), job(true), OwnWork::GoesOn),
        (json!([]), job(false), OwnWork::Unknown),
        // An older client without the fields.
        (Value::Null, Value::Null, OwnWork::Unknown),
    ] {
        agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT);
        let stop = json!({"background_tasks": tasks, "crons": crons});
        agent.report("Stop", stop, AT + 1);
        assert_eq!(agent.outcome(), Some((TurnOutcome::Done, None)));
        assert_eq!(agent.state.turn.own_work(), work, "{tasks} {crons}");
    }
    for (code, outcome) in [
        ("loop_detected", TurnOutcome::Failed),
        ("authentication_failed", TurnOutcome::SignedOut),
    ] {
        agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT + 2);
        agent.report("StopFailure", json!({"error": code}), AT + 3);
        assert_eq!(agent.outcome(), Some((outcome, Some(code))));
    }
}

#[test]
fn qwen_and_opencode_only_count_a_proved_completion() {
    let root = tempfile::tempdir().unwrap();
    for client in [AccountClient::QwenCode, AccountClient::OpenCode2] {
        let mut state = generation(client, root.path());
        state.last_stop = Some(AT);
        assert_eq!(state.ended_well_at(), None, "{client:?}");

        state.turn.remember_done(AT + 1);
        state.last_stop = Some(AT + 2);
        assert_eq!(state.ended_well_at(), Some(AT + 1), "{client:?}");
    }
}

#[test]
fn claude_does_not_count_a_stop_from_a_turn_cut_by_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    agent.report(
        "UserPromptSubmit",
        json!({"prompt": "Go on", "prompt_id": "first-prompt"}),
        AT + 1,
    );
    agent.report(
        "StopFailure",
        json!({"error": "rate_limit", "prompt_id": "first-prompt"}),
        AT + 2,
    );
    assert_eq!(agent.state.binding.state, AdapterState::AtLimit);
    agent.report("Stop", json!({"prompt_id": "first-prompt"}), AT + 3);
    assert_eq!(agent.state.ended_well_at(), None);

    agent.report(
        "UserPromptSubmit",
        json!({"prompt": "Try again", "prompt_id": "next-prompt"}),
        AT + 4,
    );
    agent.report("Stop", json!({"prompt_id": "first-prompt"}), AT + 5);
    assert_eq!(agent.state.ended_well_at(), None);
    agent.report("Stop", json!({"prompt_id": "next-prompt"}), AT + 6);
    assert_eq!(agent.state.ended_well_at(), Some(AT + 6));
}

#[test]
fn claude_records_the_end_of_a_turn_without_a_prompt_id_while_its_limit_is_held() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    agent.report("StopFailure", json!({"error": "rate_limit"}), AT + 1);
    agent.report("UserPromptSubmit", json!({"prompt": "Try again"}), AT + 2);
    assert!(agent.state.turn.end.is_none());
    agent.report("Stop", json!({}), AT + 3);
    assert_eq!(agent.state.turn.reported_end(), Some(AT + 3));
    assert_eq!(agent.state.ended_well_at(), None);
    assert!(agent.state.binding.limit.is_some());
}

#[test]
fn claude_records_background_work_named_by_a_stop_after_a_cut() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    agent.report(
        "UserPromptSubmit",
        json!({"prompt": "Keep an eye on it"}),
        AT + 1,
    );
    agent.report("StopFailure", json!({"error": "rate_limit"}), AT + 2);
    agent.report(
        "Stop",
        json!({"background_tasks": [shell("watch", "npm test")], "session_crons": []}),
        AT + 3,
    );
    assert_eq!(agent.state.turn.reported_end(), Some(AT + 3));
    assert_eq!(agent.state.turn.own_work(), OwnWork::GoesOn);
    assert_eq!(agent.state.ended_well_at(), None);
}

#[test]
fn antigravity_does_not_count_a_stop_from_a_turn_cut_by_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::Antigravity, root.path());
    let exhausted = json!({
        "terminationReason": "ERROR",
        "error": "Error 429, Status: RESOURCE_EXHAUSTED",
    });
    let completed = json!({"terminationReason": "NO_TOOL_CALL"});
    agent.report("PreInvocation", json!({}), AT + 1);
    agent.report("Stop", exhausted.clone(), AT + 2);
    assert_eq!(agent.state.binding.state, AdapterState::AtLimit);
    agent.report("Stop", completed.clone(), AT + 3);
    assert_eq!(agent.state.ended_well_at(), None);

    agent.report("PreInvocation", json!({}), AT + 4);
    agent.report("Stop", completed.clone(), AT + 5);
    assert_eq!(agent.state.ended_well_at(), Some(AT + 5));
    agent.report("PreInvocation", json!({}), AT + 6);
    agent.report("Stop", exhausted, AT + 7);
    agent.report("Stop", completed, AT + 8);
    assert_eq!(agent.state.ended_well_at(), Some(AT + 5));
}

#[test]
fn payment_sign_in_and_personal_interruptions_cannot_prove_completion() {
    for (outcome, code) in [
        (TurnOutcome::Failed, Some("billing_error")),
        (TurnOutcome::SignedOut, Some("authentication_failed")),
        (TurnOutcome::Interrupted, None),
    ] {
        let mut turn = Turn::default();
        turn.ended_by_client(AT, outcome, code, Named::default(), false);
        turn.ended_by_client(AT + 1, TurnOutcome::Done, None, Named::default(), false);
        turn.ended_by_client(AT + 2, TurnOutcome::Done, None, Named::default(), false);
        assert_eq!(turn.done_at, None, "{outcome:?}");
        assert_eq!(turn.reported_end(), Some(AT + 2));
        turn.began();
        turn.ended_by_client(AT + 3, TurnOutcome::Done, None, Named::default(), false);
        assert_eq!(turn.done_at, Some(AT + 3), "{outcome:?}");
    }
}

#[test]
fn antigravity_says_only_that_something_goes_on() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::Antigravity, root.path());
    let unauthenticated = "Error 401, Status: UNAUTHENTICATED";
    let exhausted = "Error 429, Status: RESOURCE_EXHAUSTED";
    for (reason, error, idle, outcome, work) in [
        (
            "NO_TOOL_CALL",
            "",
            Some(true),
            (TurnOutcome::Done, None),
            OwnWork::Unknown,
        ),
        (
            "NO_TOOL_CALL",
            "",
            Some(false),
            (TurnOutcome::Done, None),
            OwnWork::GoesOn,
        ),
        (
            "NO_TOOL_CALL",
            "",
            None,
            (TurnOutcome::Done, None),
            OwnWork::Unknown,
        ),
        (
            "USER_CANCELED",
            "",
            Some(true),
            (TurnOutcome::Interrupted, None),
            OwnWork::Unknown,
        ),
        (
            "ERROR",
            unauthenticated,
            Some(true),
            (TurnOutcome::SignedOut, Some("authentication_failed")),
            OwnWork::Unknown,
        ),
        (
            "ERROR",
            exhausted,
            Some(true),
            (TurnOutcome::Failed, Some("rate_limit")),
            OwnWork::Unknown,
        ),
        // A reason this version does not know: over, and nobody knows how.
        (
            "SOMETHING_NEW",
            "",
            Some(true),
            (TurnOutcome::Over, None),
            OwnWork::Unknown,
        ),
    ] {
        agent.report("PreInvocation", json!({}), AT + 1);
        assert_eq!(agent.outcome(), None);
        let mut stop = json!({"terminationReason": reason, "error": error});
        if let Some(idle) = idle {
            stop["fullyIdle"] = json!(idle);
        }
        agent.report("Stop", stop, AT + 2);
        assert_eq!(agent.outcome(), Some(outcome), "{reason}");
        assert_eq!(agent.state.turn.own_work(), work, "{reason} {idle:?}");
    }
}

#[test]
fn escape_in_antigravity_ends_the_turn_in_the_status_line_alone() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::Antigravity, root.path());
    let status = |agent: &mut Agent, state: &str, at: i64| {
        let shown = json!({"conversation_id": SESSION, "agent_state": state});
        assert!(agent.report("statusline", shown, at));
    };
    agent.report("PreInvocation", json!({}), AT + 1);
    status(&mut agent, "idle", AT + 2);
    assert_eq!(agent.outcome(), Some((TurnOutcome::Over, None)));

    // The line comes after a `Stop` too, and changes nothing that the `Stop` said.
    agent.report("PreInvocation", json!({}), AT + 3);
    let stop = json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": false});
    agent.report("Stop", stop, AT + 4);
    status(&mut agent, "idle", AT + 5);
    assert_eq!(agent.outcome(), Some((TurnOutcome::Done, None)));
    assert_eq!(agent.state.turn.own_work(), OwnWork::GoesOn);
}

/// A Codex generation bound at `AT`, and the path of its session's record.
fn codex(home: &Path) -> (Generation, PathBuf) {
    let mut state = generation(AccountClient::Codex, home);
    state.binding.session.verification = AdapterVerification::Verified;
    state.binding.session.bound_at = Some(Some(timestamp(AT)));
    let sessions = home.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let path = sessions.join(format!("rollout-2026-12-11T00-00-00-{SESSION}.jsonl"));
    (state, path)
}

fn write_rollout(path: &Path, events: &[(i64, Value)]) {
    let meta = json!({"type": "session_meta", "payload": {"id": SESSION}});
    let mut text = format!("{meta}\n");
    for (at, payload) in events {
        let row = json!({"timestamp": timestamp(*at), "type": "event_msg", "payload": payload});
        text.push_str(&format!("{row}\n"));
    }
    std::fs::write(path, text).unwrap();
}

#[test]
fn codex_ends_its_turn_with_the_code_of_its_record_and_names_no_work() {
    let failed = |info: Value| {
        let error = json!({"message": "Not to be shown", "codex_error_info": info});
        json!({"type": "task_complete", "error": error})
    };
    for (end, expected) in [
        (json!({"type": "task_complete"}), (TurnOutcome::Done, None)),
        (
            json!({"type": "turn_aborted"}),
            (TurnOutcome::Interrupted, None),
        ),
        (
            failed(json!("cyber_policy")),
            (TurnOutcome::Refused, Some("cyber_policy")),
        ),
        (
            failed(json!("bio_policy")),
            (TurnOutcome::Refused, Some("bio_policy")),
        ),
        (
            failed(json!("misalignment_policy_violation")),
            (TurnOutcome::Refused, Some("misalignment_policy_violation")),
        ),
        (
            failed(json!("unauthorized")),
            (TurnOutcome::SignedOut, Some("unauthorized")),
        ),
        // The code decides: a new policy's name is no refusal that ADE knows.
        (
            failed(json!("other_policy")),
            (TurnOutcome::Failed, Some("other_policy")),
        ),
        (
            failed(json!({"http_connection_failed": {"http_status_code": 502}})),
            (TurnOutcome::Failed, Some("http_connection_failed")),
        ),
        (failed(Value::Null), (TurnOutcome::Failed, None)),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (mut state, path) = codex(root.path());
        let started = (AT + 1, json!({"type": "task_started"}));
        write_rollout(&path, std::slice::from_ref(&started));
        codex_binding::follow_rollout(&mut state, AT + 2);
        assert_eq!(state.turn, Turn::default(), "a turn runs");
        write_rollout(&path, &[started, (AT + 3, end)]);
        codex_binding::follow_rollout(&mut state, AT + 9);
        let seen = state.turn.end.clone().unwrap();
        assert_eq!((seen.outcome, seen.code.as_deref()), expected);
        assert_eq!(seen.at, AT + 3, "the record's own time");
        assert_eq!(state.turn.own_work(), OwnWork::Unknown);
        assert!(state.turn.asks_processes());

        // What the processes showed stays while nothing new is recorded.
        state.turn.end.as_mut().unwrap().processes = OwnWork::Nothing;
        codex_binding::follow_rollout(&mut state, AT + 10);
        assert_eq!(state.turn.own_work(), OwnWork::Nothing);
        assert!(!state.turn.asks_processes());
    }
}

#[test]
fn a_resumed_codex_does_not_take_an_earlier_generations_end_for_its_own() {
    let root = tempfile::tempdir().unwrap();
    let (mut state, path) = codex(root.path());
    write_rollout(&path, &[(AT - 1, json!({"type": "task_complete"}))]);
    codex_binding::follow_rollout(&mut state, AT + 1);
    assert_eq!(state.turn, Turn::default());
}

#[test]
fn a_state_of_an_older_core_reads_as_unknown_and_a_stored_end_reads_the_same_again() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    let stop = json!({"background_tasks": [shell("b1", "npm test")], "session_crons": []});
    agent.report("Stop", stop, AT + 1);
    // The core stops: the generation ends with what its last turn said.
    agent.state.read_turn_end();
    agent.state.end(AT + 2);
    let mut stored = serde_json::to_value(&agent.state).unwrap();
    let again: Generation = serde_json::from_value(stored.clone()).unwrap();
    assert_eq!(again.turn, agent.state.turn);
    assert_eq!(again.turn.own_work(), OwnWork::GoesOn);

    stored.as_object_mut().unwrap().remove("turn").unwrap();
    let older: Generation = serde_json::from_value(stored).unwrap();
    assert_eq!(older.turn.own_work(), OwnWork::Unknown);
    assert!(older.turn.end.is_none());
}

#[test]
fn only_a_bare_wait_of_ade_is_its_own() {
    for own in [
        "ade event wait",
        "ade --session rec --project demo event wait",
        "/usr/bin/ade --json event wait --timeout 3600 --task SHOP-12",
    ] {
        assert!(only_event_wait(own), "{own}");
    }
    for other in [
        "timeout 600 ade event wait",
        "ade event wait; npm test",
        "ade event wait && npm test",
        "ade event wait | tee log",
        "ade event wait > log",
        "ade event wait &",
        "ade event wait\nnpm test",
        "ade event wait $(npm test)",
        "sh -c 'ade event wait'",
        "ade mail inbox",
        "ade event",
        "arcade event wait",
        "",
    ] {
        assert!(!only_event_wait(other), "{other}");
    }
}

const MINUTE: i64 = 60_000;
const RECORDED: &str = include_str!("../../tests/fixtures/claude/recorded-overload.jsonl");
const NONE: [(&str, Option<Effort>, i64); 0] = [];

/// The model, the effort and the time of each refusal that the generation keeps.
fn overloads(state: &Generation) -> Vec<(&str, Option<Effort>, i64)> {
    (state.overloads.iter())
        .map(|entry| (entry.model.as_str(), entry.effort, entry.at))
        .collect()
}

/// The entry that Claude Code writes for an error that ended a turn.
fn api_error(at: i64, status: Value) -> Value {
    json!({"type": "assistant", "isSidechain": false, "isApiErrorMessage": true,
        "apiErrorStatus": status, "timestamp": timestamp(at), "message": {"model": "<synthetic>"}})
}

/// A turn whose prompt came at `at` and which failed a second later.
fn claude_fails(agent: &mut Agent, at: i64, model: Option<&str>) {
    agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), at);
    let mut failure = json!({"error": "server_error"});
    if let Some(model) = model {
        failure["model"] = json!(model);
    }
    agent.report("StopFailure", failure, at + 1_000);
}

#[test]
fn a_recorded_claude_529_is_an_overload_of_the_model_its_hook_names() {
    let rows: Vec<Value> = (RECORDED.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let names: std::collections::BTreeSet<_> = (rows.iter())
        .map(|row| row["recording"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 12, "{names:?}");
    for name in names {
        let of = |kind: &str| -> Vec<Value> {
            (rows.iter())
                .filter(|row| row["recording"] == name && row["kind"] == kind)
                .map(|row| row["value"].clone())
                .collect()
        };
        let transcript = of("transcript");
        let failure = (of("hook").into_iter())
            .find(|hook| hook["hook_event_name"] == "StopFailure")
            .unwrap();
        let time = |row: &Value| parse_limit_timestamp(row["timestamp"].as_str().unwrap()).unwrap();
        let prompt = (transcript.iter())
            .rfind(|row| row["type"] == "user")
            .map(time)
            .unwrap();
        let failed = time(transcript.last().unwrap()) + 20;

        let root = tempfile::tempdir().unwrap();
        let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
        write_record(root.path(), &transcript);
        agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), prompt - 5);
        agent.report("StopFailure", failure.clone(), failed);
        assert_eq!(overloads(&agent.state), NONE, "{name}: the hook alone");
        agent.state.find_refusal(failed + 250);
        let expected = if name.contains("-529-") {
            vec![(failure["model"].as_str().unwrap(), None, failed)]
        } else {
            vec![]
        };
        assert_eq!(overloads(&agent.state), expected, "{name}");
        let code = Some((TurnOutcome::Failed, Some("server_error")));
        assert_eq!(agent.outcome(), code, "{name}: the turn's own end");
    }
}

#[test]
fn what_only_resembles_a_claude_overload_gives_none() {
    let retry = json!({"type": "system", "subtype": "api_error", "isSidechain": false,
        "timestamp": timestamp(AT + 500), "error": {"status": 529}});
    let mut subagent = api_error(AT + 500, json!(529));
    subagent["isSidechain"] = json!(true);
    let model = Some("claude-opus-5-6");
    for (what, model, rows) in [
        ("no model", None, vec![api_error(AT + 900, json!(529))]),
        ("no record yet", model, vec![]),
        (
            "the turn before",
            model,
            vec![api_error(AT - 1, json!(529))],
        ),
        ("a subagent", model, vec![subagent.clone()]),
        (
            "a subagent, then a fault",
            model,
            vec![subagent, api_error(AT + 900, json!(500))],
        ),
        (
            "retries, then a fault",
            model,
            vec![retry.clone(), api_error(AT + 900, json!(500))],
        ),
        ("503", model, vec![api_error(AT + 900, json!(503))]),
        (
            "a refused connection",
            model,
            vec![api_error(AT + 900, Value::Null)],
        ),
        ("a limit", model, vec![api_error(AT + 900, json!(429))]),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
        write_record(root.path(), &rows);
        claude_fails(&mut agent, AT, model);
        agent.state.find_refusal(AT + 1_250);
        agent.state.read_turn_end();
        assert_eq!(overloads(&agent.state), NONE, "{what}");
    }
    // The client's own retry got an answer, and the turn went on to its end.
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    write_record(root.path(), &[retry]);
    agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT);
    agent.report("Stop", json!({"model": "claude-opus-5-6"}), AT + 1_000);
    agent.state.find_refusal(AT + 1_250);
    assert_eq!(overloads(&agent.state), NONE);
}

#[test]
fn the_list_outlives_the_turn_and_has_one_entry_for_each_model() {
    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    let (opus, sonnet) = ("claude-opus-5-6", "claude-sonnet-5-6");
    let refused = |agent: &mut Agent, at: i64, model| {
        write_record(root.path(), &[api_error(at + 900, json!(529))]);
        claude_fails(agent, at, Some(model));
        agent.state.find_refusal(at + 1_250);
    };
    refused(&mut agent, AT, opus);
    let first = (opus, None, AT + 1_000);
    assert_eq!(overloads(&agent.state), [first]);

    // A turn that succeeds does not end it.
    agent.report("UserPromptSubmit", json!({"prompt": "Go on"}), AT + MINUTE);
    assert_eq!(agent.outcome(), None);
    agent.report("Stop", json!({}), AT + 2 * MINUTE);
    assert_eq!(overloads(&agent.state), [first]);

    // `/model` in between, then the first model again.
    refused(&mut agent, AT + 3 * MINUTE, sonnet);
    let second = (sonnet, None, AT + 3 * MINUTE + 1_000);
    assert_eq!(overloads(&agent.state), [first, second]);
    refused(&mut agent, AT + 20 * MINUTE, opus);
    let third = (opus, None, AT + 20 * MINUTE + 1_000);
    assert_eq!(overloads(&agent.state), [second, third]);

    // What is over goes with the next refusal.
    refused(&mut agent, AT + 40 * MINUTE, sonnet);
    let fourth = (sonnet, None, AT + 40 * MINUTE + 1_000);
    assert_eq!(overloads(&agent.state), [third, fourth]);

    // The clock had run ahead and was set back: only the refusal of now is left.
    refused(&mut agent, AT, sonnet);
    assert_eq!(overloads(&agent.state), [(sonnet, None, AT + 1_000)]);
}

/// The record can come after the hook, after the next prompt, or be read only when the core is
/// back. The entry keeps the time of its turn.
#[test]
fn a_late_overload_is_read_with_the_time_of_its_turn() {
    let model = "claude-opus-5-6";
    let expected = [(model, None, AT + 1_000)];
    let record = [api_error(AT + 900, json!(529))];

    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    claude_fails(&mut agent, AT, Some(model));
    agent.state.find_refusal(AT + 1_250);
    agent.report("UserPromptSubmit", json!({"prompt": "And?"}), AT + 1_300);
    write_record(root.path(), &record);
    agent.state.find_refusal(AT + 1_500);
    assert_eq!(overloads(&agent.state), expected);
    assert_eq!(agent.outcome(), None, "the next turn runs");

    let root = tempfile::tempdir().unwrap();
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    claude_fails(&mut agent, AT, Some(model));
    write_record(root.path(), &record);
    // The core is gone for a while. What it had stored is read back.
    let stored = serde_json::to_value(&agent.state).unwrap();
    let mut again: Generation = serde_json::from_value(stored.clone()).unwrap();
    assert_eq!(again, agent.state);
    again.find_refusal(AT + 10 * MINUTE);
    assert_eq!(overloads(&again), NONE);
    again.read_turn_end();
    assert_eq!(overloads(&again), expected);
    again.end(AT + 10 * MINUTE);
    let kept: Generation = serde_json::from_value(serde_json::to_value(&again).unwrap()).unwrap();
    assert_eq!(overloads(&kept), expected, "the ended generation keeps it");

    // A state of an older core has neither.
    let mut older = stored;
    assert!(
        older
            .as_object_mut()
            .unwrap()
            .remove("failed_turn")
            .is_some()
    );
    assert!(older.get("overloads").is_none());
    let older: Generation = serde_json::from_value(older).unwrap();
    assert_eq!((older.overloads, older.failed_turn), (vec![], None));
}

/// Writes one Codex turn for each entry: its start, its `turn_context` and its closing error.
fn write_turns(path: &Path, turns: &[(i64, Value, Value)]) {
    let mut text = json!({"type": "session_meta", "payload": {"id": SESSION}}).to_string();
    for (at, context, info) in turns {
        let error = json!({"message": "Not to be shown", "codex_error_info": info});
        for row in [
            json!({"timestamp": timestamp(at - 9), "type": "event_msg",
                "payload": {"type": "task_started"}}),
            json!({"timestamp": timestamp(at - 8), "type": "turn_context", "payload": context}),
            json!({"timestamp": timestamp(*at), "type": "event_msg",
                "payload": {"type": "task_complete", "error": error}}),
        ] {
            text.push_str(&format!("\n{row}"));
        }
    }
    text.push('\n');
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_codex_overload_has_the_model_and_the_effort_of_its_turn() {
    let context = |effort: Value| json!({"model": "gpt-6.3", "effort": effort});
    let high = context(json!("high"));
    let entry = |effort| vec![("gpt-6.3", effort, AT + 100)];
    for (context, info, expected) in [
        (high.clone(), "server_overloaded", entry(Some(Effort::High))),
        // Above the order of the efforts, and one that the client did not name.
        (
            context(json!("ultra")),
            "server_overloaded",
            entry(Some(Effort::Max)),
        ),
        (context(Value::Null), "server_overloaded", entry(None)),
        (json!({}), "server_overloaded", vec![]),
        (high.clone(), "policy_capacity_unavailable", vec![]),
        (high.clone(), "flex_unavailable", vec![]),
        (high.clone(), "rate_limit_exceeded", vec![]),
        (high.clone(), "usage_limit_exceeded", vec![]),
        (high.clone(), "internal_server_error", vec![]),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (mut state, path) = codex(root.path());
        // The turn before had another model and another end.
        let before = json!({"model": "gpt-5.5", "effort": "low"});
        write_turns(
            &path,
            &[
                (AT + 50, before, json!("internal_server_error")),
                (AT + 100, context.clone(), json!(info)),
            ],
        );
        for look in [AT + 200, AT + 450] {
            codex_binding::follow_rollout(&mut state, look);
            assert_eq!(overloads(&state), expected, "{context} {info}");
        }
    }
}

#[test]
fn a_long_codex_turn_still_names_its_model_and_an_earlier_generations_end_is_not_taken() {
    let root = tempfile::tempdir().unwrap();
    let (mut state, path) = codex(root.path());
    let context = json!({"model": "gpt-6.3", "effort": "high"});
    write_turns(&path, &[(AT - 1, context, json!("server_overloaded"))]);
    codex_binding::follow_rollout(&mut state, AT + 1);
    assert_eq!(overloads(&state), NONE);

    // More than the display state reads comes between the start of the turn and its end.
    let text = std::fs::read_to_string(&path).unwrap();
    let (start, end) = text.trim_end().rsplit_once('\n').unwrap();
    let output = json!({"type": "response_item", "payload": {"output": "x".repeat(300 * 1024)}});
    let end = end.replace(&timestamp(AT - 1), &timestamp(AT + 100));
    std::fs::write(&path, format!("{start}\n{output}\n{end}\n")).unwrap();
    // The core was not running, and reads it as it ends the generation.
    state.read_turn_end();
    let expected = [("gpt-6.3", Some(Effort::High), AT + 100)];
    assert_eq!(overloads(&state), expected);
}

#[test]
fn a_codex_entry_keeps_the_lower_effort_while_it_is_in_force() {
    let root = tempfile::tempdir().unwrap();
    let (mut state, path) = codex(root.path());
    let mut turns = Vec::new();
    for (at, effort, kept) in [
        (AT + 1, "high", Some(Effort::High)),
        (AT + 10 * MINUTE, "medium", Some(Effort::Medium)),
        (AT + 20 * MINUTE, "xhigh", Some(Effort::Medium)),
        // Half an hour after the last one it is over.
        (AT + 50 * MINUTE, "xhigh", Some(Effort::Xhigh)),
    ] {
        let context = json!({"model": "gpt-6.3", "effort": effort});
        turns.push((at, context, json!("server_overloaded")));
        write_turns(&path, &turns);
        codex_binding::follow_rollout(&mut state, at + 250);
        codex_binding::follow_rollout(&mut state, at + 500);
        assert_eq!(overloads(&state), [("gpt-6.3", kept, at)]);
    }
}

#[test]
fn a_qwen_529_of_the_subscription_is_an_overload_when_no_answer_followed_it() {
    let event = |name: &str, status: u64, auth: &str, model: Option<&str>| {
        json!({"type": "system", "subtype": "ui_telemetry", "systemPayload": {"uiEvent": {
            "event.name": name, "prompt_id": "p-1", "status_code": status, "auth_type": auth,
            "model": model}}})
    };
    let (own, model) = ("qwen-subscription", Some("qwen4-coder"));
    let refused = event("qwen-code.api_error", 529, own, model);
    let answered = event("qwen-code.api_response", 200, own, model);
    let mut other_prompt = refused.clone();
    other_prompt["systemPayload"]["uiEvent"]["prompt_id"] = json!("p-1#explore");
    let entry = vec![("qwen4-coder", None, AT + 1)];
    for (what, rows, expected) in [
        ("refused", vec![refused.clone()], entry.clone()),
        (
            "an answer first",
            vec![answered.clone(), refused.clone()],
            entry,
        ),
        ("an answer after", vec![refused.clone(), answered], vec![]),
        ("a subagent's prompt", vec![other_prompt], vec![]),
        (
            "then a fault",
            vec![refused, event("qwen-code.api_error", 503, own, model)],
            vec![],
        ),
        (
            "credits",
            vec![event("qwen-code.api_error", 402, own, model)],
            vec![],
        ),
        (
            "an API key's provider",
            vec![event("qwen-code.api_error", 529, "openai", model)],
            vec![],
        ),
        (
            "no model",
            vec![event("qwen-code.api_error", 529, own, None)],
            vec![],
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let record = (root.path().join("projects/shop/chats")).join(format!("{SESSION}.jsonl"));
        let mut agent = Agent {
            state: generation(AccountClient::QwenCode, root.path()),
            source: AdapterReportSource::QwenHook,
        };
        let start = json!({"source": "startup", "transcript_path": record});
        assert!(agent.report("SessionStart", start, AT));
        agent.report("UserPromptSubmit", json!({"prompt_id": "p-1"}), AT);
        let failure = json!({"prompt_id": "p-1", "error": "server_error"});
        agent.report("StopFailure", failure, AT + 1);
        agent.state.find_refusal(AT + 2);
        assert_eq!(overloads(&agent.state), NONE, "{what}: no record yet");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let lines: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(&record, lines).unwrap();
        agent.state.find_refusal(AT + 250);
        assert_eq!(overloads(&agent.state), expected, "{what}");
    }
}

/// However a client goes on from its limit, the stop and its reset are kept until a good turn.
#[test]
fn every_way_on_from_a_limit_keeps_the_stop_and_its_reset() {
    use crate::wire::agents::{AdapterLimit, AdapterLimitKind, AdapterLimitSource};

    let kept = |state: &Generation| state.left_limit().map(|left| (left.since, left.resets_at));
    let stands = |state: &mut Generation, at: i64| {
        state.binding.state = AdapterState::AtLimit;
        state.binding.state_since = timestamp(at);
        state.binding.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at: Some(timestamp(AT + 90_000)),
            source: AdapterLimitSource::Forwarder,
        });
    };
    let stop = Some((AT + 5, Some(AT + 90_000)));
    let root = tempfile::tempdir().unwrap();
    let resumed = json!({"notification_type": "quota_auto_resume_fired"});
    let working = json!({"conversation_id": SESSION, "agent_state": "working"});
    for (client, event, payload) in [
        (AccountClient::ClaudeCode, "UserPromptSubmit", json!({})),
        (AccountClient::ClaudeCode, "PermissionRequest", json!({})),
        (AccountClient::ClaudeCode, "Notification", resumed),
        (
            AccountClient::ClaudeCode,
            "SessionStart",
            json!({"source": "resume"}),
        ),
        (AccountClient::QwenCode, "UserPromptSubmit", json!({})),
        (AccountClient::QwenCode, "PermissionRequest", json!({})),
        (AccountClient::Antigravity, "PreInvocation", json!({})),
        (AccountClient::Antigravity, "statusline", working),
    ] {
        let mut agent = Agent::start(client, root.path());
        agent.state.turn.remember_done(AT + 1);
        stands(&mut agent.state, AT + 5);
        agent.report(event, payload.clone(), AT + 9);
        assert_eq!(
            kept(&agent.state),
            stop,
            "{client:?}: {event} lost the stop"
        );

        // The good end of a turn takes it away, also once adehq has lost the session.
        agent.state.turn.remember_done(AT + 20);
        assert_eq!(kept(&agent.state), None, "{client:?}: {event}");
        if client == AccountClient::ClaudeCode && event != "SessionStart" {
            agent.report("SessionStart", json!({"source": "resume"}), AT + 30);
            assert_eq!(kept(&agent.state), None, "{client:?}: {event}");
        }
    }

    // `/clear` begins another session in the same tab. It is still the same agent, so a good turn of
    // the new session ends the stop.
    let mut agent = Agent::start(AccountClient::ClaudeCode, root.path());
    stands(&mut agent.state, AT + 5);
    agent.report("SessionEnd", json!({"reason": "clear"}), AT + 6);
    let mut cleared = |event: &str, mut payload: Value, at: i64| {
        payload["session_id"] = json!("7d1908e8-0f34-4ec7-9435-f6c3e4ccb37b");
        let report = ReportArgs {
            terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        assert!(agent.state.report(&report, at), "{event}");
        kept(&agent.state)
    };
    let start = cleared("SessionStart", json!({"source": "clear"}), AT + 7);
    assert_eq!(start, stop, "/clear lost the stop");
    let works = cleared("UserPromptSubmit", json!({}), AT + 8);
    assert_eq!(works, stop, "the turn after /clear lost the stop");
    let done = cleared("Stop", json!({}), AT + 9);
    assert_eq!(done, None, "a good turn after /clear left the stop");

    let (mut state, path) = codex(root.path());
    stands(&mut state, AT + 5);
    write_rollout(&path, &[(AT + 8, json!({"type": "task_started"}))]);
    codex_binding::follow_rollout(&mut state, AT + 9);
    assert_eq!(state.binding.state, AdapterState::Running);
    assert_eq!(kept(&state), stop, "Codex lost the stop");
}

/// A generation that only stood at the stop of the one before it has left none of its own.
#[test]
fn a_codex_that_goes_on_from_an_earlier_generations_stop_keeps_none_of_its_own() {
    let root = tempfile::tempdir().unwrap();
    let (mut state, path) = codex(root.path());
    state.carried_limit = Some(crate::agents::claude::CarriedLimit {
        generation: 1,
        since: AT + 5,
        resets_at: None,
        by_person: false,
    });
    state.binding.state = AdapterState::AtLimit;
    state.binding.state_since = timestamp(AT + 5);
    write_rollout(&path, &[(AT + 8, json!({"type": "task_started"}))]);
    codex_binding::follow_rollout(&mut state, AT + 9);
    assert_eq!(state.binding.state, AdapterState::Running);
    assert_eq!(
        state.left_limit(),
        None,
        "it took an earlier stop for its own"
    );
}

#[test]
fn codex_exit_keeps_a_limit_written_after_the_last_poll() {
    let root = tempfile::tempdir().unwrap();
    let (mut state, path) = codex(root.path());
    let started = (AT + 10, json!({"type": "task_started", "turn_id": "cut"}));
    write_rollout(&path, std::slice::from_ref(&started));
    codex_binding::follow_rollout(&mut state, AT + 20);
    assert_eq!(state.binding.state, AdapterState::Running);

    let stopped = AT + 30;
    let limit = json!({
        "type": "task_complete", "turn_id": "cut",
        "error": {"codex_error_info": "usage_limit_exceeded"},
    });
    write_rollout(&path, &[started, (stopped, limit)]);
    // No poll between the record and exit. Use the reader called by the PTY finalizer.
    state.read_turn_end();
    state.end(AT + 40);

    assert_eq!(
        state.turn.end.as_ref().and_then(|end| end.code.as_deref()),
        Some("usage_limit_exceeded")
    );
    assert_eq!(state.ended_well_at(), None);
    assert_eq!(
        state.ended_at_limit_since,
        Some(stopped),
        "the final rollout read lost the stop"
    );
    assert_eq!(state.ended_in, Some(AdapterState::AtLimit));
}

fn qwen_prompt_after_late_billing_record(
    home: &Path,
    prompt: &str,
    status: u16,
    auth: &str,
) -> Agent {
    let record = home
        .join("projects/shop/chats")
        .join(format!("{SESSION}.jsonl"));
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, "").unwrap();
    let mut agent = Agent {
        state: generation(AccountClient::QwenCode, home),
        source: AdapterReportSource::QwenHook,
    };
    let start = json!({"source": "startup", "transcript_path": record});
    assert!(agent.report("SessionStart", start, AT));
    assert!(agent.report("UserPromptSubmit", json!({"prompt_id": "cut"}), AT + 10));

    let failure = json!({"prompt_id": "cut", "error": "billing_error"});
    assert!(agent.report("StopFailure", failure, AT + 20));
    assert_eq!(agent.state.binding.state, AdapterState::WaitingInput);
    assert!(agent.state.take_effects().is_empty());

    let late = json!({
        "type": "system", "subtype": "ui_telemetry", "systemPayload": {"uiEvent": {
            "event.name": "qwen-code.api_error", "prompt_id": prompt,
            "status_code": status, "auth_type": auth,
            "error_message": "You've used up your weekly credits.",
        }},
    });
    std::fs::write(&record, format!("{late}\n")).unwrap();
    let next = json!({"prompt_id": "next"});
    assert!(agent.report("UserPromptSubmit", next, AT + 30));
    assert_eq!(agent.state.binding.state, AdapterState::Running);
    assert!(agent.state.binding.limit.is_none());
    assert!(!agent.state.quiet_since_limit(None));
    agent
}

#[test]
fn qwen_next_prompt_reads_the_previous_prompts_late_subscription_402() {
    use crate::agents::qwen::Effect;

    let root = tempfile::tempdir().unwrap();
    let mut agent =
        qwen_prompt_after_late_billing_record(root.path(), "cut", 402, "qwen-subscription");
    assert_eq!(
        agent.state.take_effects(),
        [Effect::QuotaExhausted],
        "the next prompt lost the preceding subscription quota stop"
    );
    assert!(agent.state.left_limit().is_some());
    assert_eq!(agent.state.ended_well_at(), None);
}

#[test]
fn qwen_next_prompt_does_not_book_other_billing_evidence_as_subscription_quota() {
    for (prompt, status, auth) in [
        ("next", 402, "qwen-subscription"),
        ("cut", 403, "qwen-subscription"),
        ("cut", 402, "openai"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut agent = qwen_prompt_after_late_billing_record(root.path(), prompt, status, auth);
        assert!(
            agent.state.take_effects().is_empty(),
            "{prompt} {status} {auth}"
        );
    }
}

#[test]
fn undated_or_older_codex_rollout_evidence_leaves_a_known_stop() {
    use std::io::Write as _;

    let root = tempfile::tempdir().unwrap();
    let (mut state, path) = codex(root.path());
    let stopped = AT + 20;
    let limit = (
        stopped,
        json!({"type": "task_complete", "turn_id": "cut",
        "error": {"codex_error_info": "usage_limit_exceeded"}}),
    );
    write_rollout(&path, std::slice::from_ref(&limit));
    codex_binding::follow_rollout(&mut state, AT + 30);
    assert_eq!(state.binding.state, AdapterState::AtLimit);
    let observed = state.binding.state_since.clone();

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    let without_time = json!({"type": "event_msg", "payload": {"type": "task_started"}});
    writeln!(file, "{without_time}").unwrap();
    drop(file);
    let mut exiting = state.clone();
    codex_binding::follow_rollout(&mut state, AT + 40);
    assert_eq!(
        state.binding.state,
        AdapterState::AtLimit,
        "an undated start cleared a known stop"
    );
    assert_eq!(state.binding.state_since, observed);

    for old in [AT - 1, AT + 10] {
        write_rollout(&path, &[(old, json!({"type": "task_started"}))]);
        codex_binding::follow_rollout(&mut state, AT + 50);
        assert_eq!(
            state.binding.state,
            AdapterState::AtLimit,
            "an older tail cleared a known stop"
        );
        assert_eq!(state.binding.state_since, observed);
    }

    // A final read of the predecessor has a valid stop followed by an undated row and a dated successor.
    exiting.binding.state = AdapterState::Running;
    let successor = (
        AT + 50,
        json!({"type": "task_started", "turn_id": "successor"}),
    );
    write_rollout(&path, &[limit.clone(), successor]);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{without_time}").unwrap();
    drop(file);
    exiting.read_turn_end_through(AT + 40);
    assert_eq!(
        exiting.binding.state,
        AdapterState::AtLimit,
        "an undated tail hid the dated stop"
    );
    assert_eq!(exiting.binding.state_since, observed);

    // Appending an old event after an actual good end does not hide that end.
    write_rollout(
        &path,
        &[
            limit,
            (AT + 60, json!({"type": "task_complete", "turn_id": "good"})),
            (AT + 10, json!({"type": "task_started", "turn_id": "older"})),
        ],
    );
    state.read_turn_end_through(AT + 70);
    assert_eq!(state.binding.state, AdapterState::WaitingInput);
    assert_eq!(state.ended_well_at(), Some(AT + 60));
    assert!(state.left_limit().is_none());
}
