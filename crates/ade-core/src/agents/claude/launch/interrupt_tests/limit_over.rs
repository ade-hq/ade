//! When the limit that a session met is over (docs/contracts/adapters.md 6.2).
use super::*;
use crate::{
    agents::claude::LimitRefusal,
    wire::agents::AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput},
};

fn at_limit(root: &Path) -> LaunchPlan {
    let mut plan = plan(root, Some("2.1.335"), None);
    report(&mut plan, "SessionStart", json!({"source": "startup"}));
    refused(&mut plan);
    plan
}

/// A report of the turn that `prompt` begins. The client names that turn in each of them.
fn own(plan: &mut LaunchPlan, event: &str, mut payload: Value) -> AdapterState {
    payload["prompt_id"] = json!("next");
    report(plan, event, payload)
}

fn prompt(plan: &mut LaunchPlan) {
    let state = own(plan, "UserPromptSubmit", json!({"prompt": "Go on"}));
    assert_eq!(state, Running);
}

fn refused(plan: &mut LaunchPlan) {
    prompt(plan);
    let state = own(plan, "StopFailure", json!({"error": "rate_limit"}));
    assert_eq!((state, limited(plan)), (AtLimit, true));
}

fn limited(plan: &LaunchPlan) -> bool {
    plan.generation.binding.limit.is_some()
}

/// A report that was too long for the forwarder comes as its name alone.
fn cut(plan: &mut LaunchPlan, event: &str) {
    let report = ReportArgs {
        terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
        generation: 1,
        source: AdapterReportSource::ClaudeHook,
        event: Some(event.into()),
        payload_bytes: 1 << 20,
        payload: object(json!({})),
        truncated: true,
        host: None,
    };
    assert!(!plan.generation.report(&report, AT));
}

#[test]
fn an_answer_after_the_limit_ends_it_and_a_prompt_alone_does_not() {
    let scratch = tempfile::tempdir().unwrap();
    let tool = json!({"tool_name": "Read"});
    for (event, payload, state) in [
        ("PostToolUse", tool.clone(), Running),
        ("PermissionRequest", tool, WaitingApproval),
        ("Stop", json!({}), WaitingInput),
    ] {
        let mut plan = at_limit(scratch.path());
        prompt(&mut plan);
        assert!(limited(&plan), "{event}");
        assert_eq!(own(&mut plan, event, payload), state);
        assert!(!limited(&plan), "{event}");
        // The next limit is a new one.
        refused(&mut plan);
    }
}

#[test]
fn a_prompt_without_an_answer_leaves_the_limit() {
    let scratch = tempfile::tempdir().unwrap();
    let mut plan = at_limit(scratch.path());
    refused(&mut plan);
    prompt(&mut plan);
    let state = own(&mut plan, "StopFailure", json!({"error": "server_error"}));
    assert_eq!((state, limited(&plan)), (WaitingInput, true));
    prompt(&mut plan);
    let stopped = json!({"source": "user", "reason": "stop", "via": "terminal"});
    assert_eq!(own(&mut plan, "Interrupt", stopped), WaitingInput);
    assert!(limited(&plan));
}

#[test]
fn a_tool_that_ends_while_the_session_stands_at_its_limit_is_no_answer() {
    let scratch = tempfile::tempdir().unwrap();
    let mut plan = at_limit(scratch.path());
    let tool = json!({"tool_name": "Read"});
    assert_eq!(own(&mut plan, "PostToolUse", tool), AtLimit);
    assert!(limited(&plan));
}

/// The turn that met the limit ends once more, by a late or a repeated report.
#[test]
fn a_stop_without_a_new_prompt_leaves_the_limit() {
    let scratch = tempfile::tempdir().unwrap();
    let mut plan = at_limit(scratch.path());
    for _ in 0..2 {
        own(&mut plan, "Stop", json!({}));
        assert!(limited(&plan));
    }
    cut(&mut plan, "Stop");
    assert!(limited(&plan));
}

/// In the dialogue the stream tells the refusal, before the hook of the same turn or after it.
#[test]
fn a_stop_after_a_limit_told_by_the_stream_leaves_it() {
    let scratch = tempfile::tempdir().unwrap();
    let resets_at = AT + 3_600_000;
    let refusal = LimitRefusal { resets_at, at: AT };
    let failure = json!({"error": "rate_limit"});
    for stream_first in [true, false] {
        let mut plan = plan(scratch.path(), Some("2.1.335"), None);
        report(&mut plan, "SessionStart", json!({"source": "startup"}));
        prompt(&mut plan);
        if stream_first {
            plan.generation.refused_at_limit(refusal.clone(), AT);
            // The stream alone sets no limit: the hook of the turn completes the proof.
            assert!(!limited(&plan));
        }
        own(&mut plan, "StopFailure", failure.clone());
        if !stream_first {
            plan.generation.refused_at_limit(refusal.clone(), AT);
        }
        assert_eq!(plan.generation.stands_until(AT), Some(resets_at));
        own(&mut plan, "Stop", json!({}));
        assert_eq!(plan.generation.stands_until(AT), Some(resets_at));

        // An answer before the reset ends the limit, and what the account was told is still known.
        prompt(&mut plan);
        own(&mut plan, "Stop", json!({}));
        assert!(!limited(&plan));
        assert_eq!(plan.generation.stands_until(AT), None);
        assert_eq!(plan.generation.limit_reset(AT), Some(resets_at));
        assert_eq!(plan.generation.limit_reset(resets_at), None);
    }
}

/// It can be of the turn before as well, so the next whole report of the turn has to end the limit.
#[test]
fn an_answer_too_long_for_the_forwarder_leaves_the_limit_to_the_next_report() {
    let scratch = tempfile::tempdir().unwrap();
    for event in ["PostToolUse", "Stop"] {
        let mut plan = at_limit(scratch.path());
        prompt(&mut plan);
        cut(&mut plan, event);
        assert!(limited(&plan), "{event}");
        own(&mut plan, "PostToolUse", json!({"tool_name": "Read"}));
        assert!(!limited(&plan), "{event}");
    }
    // Nobody can tell which turn a prompt too long for the forwarder began. The next one counts.
    let mut plan = at_limit(scratch.path());
    cut(&mut plan, "UserPromptSubmit");
    own(&mut plan, "Stop", json!({}));
    assert!(limited(&plan));
    prompt(&mut plan);
    own(&mut plan, "Stop", json!({}));
    assert!(!limited(&plan));
}

/// What the turn before the prompt left behind reports after it, and the new turn has no answer yet.
#[test]
fn a_late_report_of_the_turn_before_is_no_answer() {
    let scratch = tempfile::tempdir().unwrap();
    for event in ["PostToolUse", "PermissionRequest", "Stop"] {
        for late in [
            json!({"prompt_id": "old"}),
            json!({"prompt_id": "new", "agent_id": "a1"}),
        ] {
            let mut plan = at_limit(scratch.path());
            let next = json!({"prompt": "Go on", "prompt_id": "new"});
            report(&mut plan, "UserPromptSubmit", next);
            report(&mut plan, event, late.clone());
            assert!(limited(&plan), "{event} {late}");
            // It does not take the prompt back either: the answer of the new turn still counts.
            report(&mut plan, "PostToolUse", json!({"prompt_id": "new"}));
            assert!(!limited(&plan), "{event} {late}");
        }
    }
    let mut plan = at_limit(scratch.path());
    let next = json!({"prompt": "Go on", "prompt_id": "new"});
    report(&mut plan, "UserPromptSubmit", next);
    let failed = json!({"error": "server_error", "prompt_id": "old"});
    report(&mut plan, "StopFailure", failed);
    assert!(limited(&plan));
    report(&mut plan, "PostToolUse", json!({"prompt_id": "new"}));
    assert!(!limited(&plan));
}

/// A session tells the limit of the week, goes on before its reset and meets the limit of five hours.
/// The account's reading keeps both windows, so what the session told stands until the later one.
#[test]
fn a_second_limit_that_resets_sooner_leaves_what_was_told_of_the_first() {
    let scratch = tempfile::tempdir().unwrap();
    let (sooner, later) = (AT + 3_600_000, AT + 6 * 86_400_000);
    for answered_at in [AT, sooner] {
        let mut plan = plan(scratch.path(), Some("2.1.335"), None);
        report(&mut plan, "SessionStart", json!({"source": "startup"}));
        for resets_at in [later, sooner] {
            prompt(&mut plan);
            own(&mut plan, "StopFailure", json!({"error": "rate_limit"}));
            plan.generation
                .refused_at_limit(LimitRefusal { resets_at, at: AT }, AT);
            assert_eq!(plan.generation.stands_until(AT), Some(resets_at));
            if resets_at == later {
                prompt(&mut plan);
                own(&mut plan, "Stop", json!({}));
            }
        }
        let told = |plan: &LaunchPlan, at| {
            let agent = &plan.generation;
            (agent.stands_until(at), agent.limit_reset(at))
        };
        assert_eq!(told(&plan, sooner - 1), (Some(sooner), Some(later)));
        assert_eq!(told(&plan, sooner), (None, Some(later)));
        // It goes on once more, before the sooner reset or after it.
        prompt(&mut plan);
        let session = &plan.generation.binding.session.id;
        let payload =
            json!({"hook_event_name": "Stop", "session_id": session, "prompt_id": "next"});
        let stop = ReportArgs {
            terminal_id: "01a254bc-f780-7006-8006-5eed00000006".into(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some("Stop".into()),
            payload_bytes: payload.to_string().len() as u64,
            payload: object(payload),
            truncated: false,
            host: None,
        };
        assert!(plan.generation.report(&stop, answered_at));
        assert!(!limited(&plan));
        assert_eq!(told(&plan, sooner), (None, Some(later)));
        assert_eq!(told(&plan, later), (None, None));
    }
}
