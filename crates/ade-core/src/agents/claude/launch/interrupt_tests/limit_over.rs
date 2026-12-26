//! When the limit that a session met is over (docs/contracts/adapters.md 6.2).
use super::*;
use crate::wire::agents::AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};

fn at_limit(root: &Path) -> LaunchPlan {
    let mut plan = plan(root, Some("2.1.335"), None);
    report(&mut plan, "SessionStart", json!({"source": "startup"}));
    refused(&mut plan);
    plan
}

fn prompt(plan: &mut LaunchPlan) {
    let state = report(plan, "UserPromptSubmit", json!({"prompt": "Go on"}));
    assert_eq!(state, Running);
}

fn refused(plan: &mut LaunchPlan) {
    prompt(plan);
    let state = report(plan, "StopFailure", json!({"error": "rate_limit"}));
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
        assert_eq!(report(&mut plan, event, payload), state);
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
    let state = report(&mut plan, "StopFailure", json!({"error": "server_error"}));
    assert_eq!((state, limited(&plan)), (WaitingInput, true));
    prompt(&mut plan);
    assert_eq!(interrupt(&mut plan, "stop"), WaitingInput);
    assert!(limited(&plan));
}

#[test]
fn a_tool_that_ends_while_the_session_stands_at_its_limit_is_no_answer() {
    let scratch = tempfile::tempdir().unwrap();
    let mut plan = at_limit(scratch.path());
    let tool = json!({"tool_name": "Read"});
    assert_eq!(report(&mut plan, "PostToolUse", tool), AtLimit);
    assert!(limited(&plan));
}

#[test]
fn an_answer_too_long_for_the_forwarder_ends_the_limit_too() {
    let scratch = tempfile::tempdir().unwrap();
    for event in ["PostToolUse", "Stop"] {
        let mut plan = at_limit(scratch.path());
        cut(&mut plan, "UserPromptSubmit");
        assert!(limited(&plan), "{event}");
        cut(&mut plan, event);
        assert!(!limited(&plan), "{event}");
    }
}
