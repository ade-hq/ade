use serde_json::json;

use super::*;

const TAB: (&str, u64) = ("tab", 1);

fn report(
    source: AdapterReportSource,
    event: Option<&str>,
    payload: serde_json::Value,
) -> ReportArgs {
    ReportArgs {
        terminal_id: TAB.0.into(),
        generation: TAB.1,
        source,
        event: event.map(str::to_owned),
        payload: payload.as_object().unwrap().clone(),
        truncated: false,
        payload_bytes: 0,
        host: None,
    }
}

fn refuse(registry: &Registry, op: &str, at: Millis) {
    registry.request(TAB, op, true, Err(Some("not_in_set")), at);
}

/// The operation, the count and the beginning of the case that would be told now.
fn reached(registry: &Registry) -> Option<(String, u64, Millis)> {
    let case = registry.refusals(TAB, "work", 0)?;
    Some((case.op, case.count, case.since))
}

fn warning(kind: TaskWorkerWarningKind) -> TaskWorkerWarning {
    record(kind, 0, 1, None, None)
}

#[test]
fn a_status_line_is_a_sign_only_when_it_says_something_new() {
    use AdapterReportSource::{AntigravityHook, ClaudeHook, ClaudeStatusline};
    let registry = Registry::default();
    let life = || registry.seen(TAB).0;
    let claude = |prompt: &str, api_ms: u64| {
        let cost = json!({"total_api_duration_ms": api_ms, "total_duration_ms": 7});
        report(
            ClaudeStatusline,
            None,
            json!({"prompt_id": prompt, "cost": cost}),
        )
    };
    registry.report(&claude("one", 5), 10);
    assert_eq!(life(), Some(10));
    registry.report(&claude("one", 5), 20);
    assert_eq!(life(), Some(10));
    registry.report(&claude("one", 6), 30);
    assert_eq!(life(), Some(30));
    registry.report(&claude("two", 6), 40);
    assert_eq!(life(), Some(40));

    let line = |state: &str| {
        report(
            AntigravityHook,
            Some("statusline"),
            json!({"agent_state": state}),
        )
    };
    registry.report(&line("tool_use"), 50);
    registry.report(&line("tool_use"), 60);
    assert_eq!(life(), Some(50));
    registry.report(&line("working"), 70);
    assert_eq!(life(), Some(70));
    // A hook is one each time.
    let hook = report(ClaudeHook, Some("PostToolUse"), json!({}));
    registry.report(&hook, 80);
    registry.report(&hook, 90);
    assert_eq!(life(), Some(90));
}

#[test]
fn three_refusals_in_a_row_are_a_case_and_an_accepted_order_begins_a_new_row() {
    let registry = Registry::default();
    refuse(&registry, "agent.start", 1);
    refuse(&registry, "agent.start", 2);
    // An accepted order.
    registry.request(TAB, "mail.send", true, Ok(()), 3);
    refuse(&registry, "agent.start", 4);
    refuse(&registry, "agent.start", 5);
    assert_eq!(reached(&registry), None);
    // The command looks the role up before each order, and another failure is no answer to this one.
    registry.request(TAB, "role.list", false, Ok(()), 6);
    registry.request(TAB, "mail.send", true, Err(None), 7);
    refuse(&registry, "agent.start", 8);
    assert_eq!(reached(&registry), Some(("agent.start".into(), 3, 4)));
}

#[test]
fn an_accepted_look_up_ends_the_row_of_its_own_operation() {
    let registry = Registry::default();
    for at in 1..=5 {
        registry.request(TAB, "task.get", false, Err(Some("outside_scope")), at);
        registry.request(TAB, "task.get", false, Ok(()), at);
    }
    assert_eq!(reached(&registry), None);
}

#[test]
fn other_operations_and_other_reasons_are_cases_of_their_own() {
    let registry = Registry::default();
    for at in 1..=2 {
        refuse(&registry, "agent.start", at);
        refuse(&registry, "agent.stop", at);
        registry.request(TAB, "agent.start", true, Err(Some("outside_scope")), at);
    }
    assert_eq!(reached(&registry), None);
}

#[test]
fn twenty_refusals_in_the_generation_are_a_case_without_a_row() {
    let registry = Registry::default();
    for at in 1..REFUSED_IN_ALL as Millis {
        refuse(&registry, "agent.start", at);
        registry.request(TAB, "mail.send", true, Ok(()), at);
    }
    assert_eq!(reached(&registry), None);
    refuse(&registry, "agent.start", 50);
    assert_eq!(reached(&registry), Some(("agent.start".into(), 20, 1)));
}

#[test]
fn a_refusal_is_told_once_and_not_to_a_later_assignment() {
    let registry = Registry::default();
    for at in 10..13 {
        refuse(&registry, "agent.start", at);
    }
    assert_eq!(registry.refusals(TAB, "later", 13), None);
    let case = registry.refusals(TAB, "work", 12).unwrap();
    let kind = TaskWorkerWarningKind::Refusals;
    registry.told(TAB, ("task", "work"), case.case(), warning(kind));
    for at in 13..60 {
        refuse(&registry, "agent.start", at);
    }
    assert_eq!(registry.refusals(TAB, "work", 12), None);
    assert_eq!(registry.standing("work"), Some(warning(kind)));
}

#[test]
fn the_first_kind_of_the_table_is_shown_and_a_silence_ends() {
    let registry = Registry::default();
    let (silent, refusals) = (
        TaskWorkerWarningKind::Silent,
        TaskWorkerWarningKind::Refusals,
    );
    let ids = ("task", "work");
    let refused = Case::Refusals("agent.start".into(), "not_in_set".into());
    registry.told(TAB, ids, refused, warning(refusals));
    assert_eq!(registry.stands_again(TAB, "work", &Case::Silent(5)), None);
    registry.told(TAB, ids, Case::Silent(5), warning(silent));
    assert_eq!(registry.standing("work"), Some(warning(silent)));
    assert_eq!(registry.standing("other"), None);
    assert_eq!(
        registry.stands_again(TAB, "work", &Case::Silent(5)),
        Some(false)
    );
    assert!(registry.heard(TAB, "work"));
    assert!(!registry.heard(TAB, "work"));
    assert_eq!(registry.standing("work"), Some(warning(refusals)));
    // The same silence is shown again and told to nobody.
    assert_eq!(
        registry.stands_again(TAB, "work", &Case::Silent(5)),
        Some(true)
    );
    assert_eq!(registry.standing("work"), Some(warning(silent)));
}

#[test]
fn everything_ends_with_its_generation() {
    let registry = Registry::default();
    let kind = TaskWorkerWarningKind::Silent;
    refuse(&registry, "agent.start", 1);
    refuse(&registry, "agent.start", 2);
    registry.told(TAB, ("task", "work"), Case::Silent(1), warning(kind));
    assert!(registry.ended("tab", 2).is_empty());
    assert_eq!(registry.ended("tab", 1), ["task"]);
    assert_eq!(registry.standing("work"), None);
    refuse(&registry, "agent.start", 3);
    assert_eq!(reached(&registry), None);

    // The next one starts from nothing, and a late word of the last one is not taken for its own.
    registry.alive("tab", 2, 10);
    registry.looked("tab", 2, Some(Left::Nothing));
    registry.alive("tab", 1, 20);
    assert_eq!(registry.seen(("tab", 2)), (Some(10), Some(Left::Nothing)));
    assert_eq!(registry.seen(TAB), (None, None));
}
