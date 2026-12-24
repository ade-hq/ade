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
fn refusals_before_the_task_are_told_only_when_they_go_on_inside_it() {
    let registry = Registry::default();
    let since_the_task = || {
        let case = registry.refusals(TAB, "work", 10)?;
        Some((case.op, case.count, case.since))
    };
    for at in 1..=3 {
        refuse(&registry, "agent.start", at);
        refuse(&registry, "agent.stop", at);
    }
    assert_eq!(since_the_task(), None, "a task that starts tells nothing");
    refuse(&registry, "agent.stop", 11);
    assert_eq!(since_the_task(), Some(("agent.stop".into(), 4, 1)));
    let told = registry.refusals(TAB, "work", 10).unwrap().case();
    let kind = TaskWorkerWarningKind::Refusals;
    registry.told(TAB, ("task", "work"), told, warning(kind));

    registry.request(TAB, "mail.send", true, Ok(()), 12);
    refuse(&registry, "agent.start", 13);
    refuse(&registry, "agent.start", 14);
    assert_eq!(since_the_task(), None, "two are no row");
    refuse(&registry, "agent.start", 15);
    assert_eq!(since_the_task(), Some(("agent.start".into(), 3, 13)));

    // Once in the generation: the next task hears nothing of what was told.
    for at in 21..=23 {
        refuse(&registry, "agent.stop", at);
    }
    assert_eq!(registry.refusals(TAB, "next", 20), None);
}

/// The same call `times`, one in each millisecond from `from`.
fn call(registry: &Registry, input: u8, times: u64, from: Millis) {
    let calls = (from..).take(times as usize).map(|at| {
        Step::Call(Call {
            id: None,
            digest: Some([input; 32]),
            command: false,
            at,
        })
    });
    registry.recorded(TAB, calls.collect());
}

/// The count and the beginning of the case that would be told now.
fn repeated(registry: &Registry) -> Option<(u64, Millis)> {
    let case = registry.repeats(TAB, "work", 0)?;
    Some((case.count, case.since))
}

/// An agent looks for the same file and asks for the same status in turn.
#[test]
fn twenty_equal_calls_in_one_turn_are_a_case_also_with_others_between() {
    let registry = Registry::default();
    for at in 1..REPEATED as Millis {
        call(&registry, 1, 1, at);
        call(&registry, 2, 1, at);
        call(&registry, 100 + at as u8, 1, at);
    }
    assert_eq!(repeated(&registry), None);
    call(&registry, 1, 1, 50);
    assert_eq!(repeated(&registry), Some((20, 1)));
    // One notice for the turn: the other call belongs to the same loop.
    call(&registry, 2, 5, 60);
    assert_eq!(repeated(&registry), Some((24, 1)));
}

#[test]
fn a_new_turn_counts_from_nothing_and_a_call_that_waits_is_not_counted() {
    let registry = Registry::default();
    call(&registry, 1, REPEATED - 1, 1);
    registry.recorded(TAB, vec![Step::Turn]);
    call(&registry, 1, REPEATED - 1, 30);
    // The client reports the end of the turn, whatever its record says.
    assert!(!registry.turn(TAB, "work", true));
    call(&registry, 1, REPEATED - 1, 60);
    let wait = Step::Call(Call {
        id: Some("wait".into()),
        digest: None,
        command: false,
        at: 90,
    });
    registry.recorded(TAB, vec![wait; 2 * REPEATED as usize]);
    assert_eq!(repeated(&registry), None);
}

#[test]
fn a_loop_is_told_once_in_its_turn_and_stands_until_the_turn_ends() {
    let registry = Registry::default();
    let kind = TaskWorkerWarningKind::Repeating;
    call(&registry, 1, REPEATED, 10);
    assert_eq!(registry.repeats(TAB, "later", 40), None);
    let case = registry.repeats(TAB, "work", 10).unwrap();
    registry.told(TAB, ("task", "work"), case.case(), warning(kind));
    call(&registry, 1, REPEATED, 40);
    call(&registry, 2, REPEATED, 40);
    assert_eq!(registry.repeats(TAB, "work", 10), None);
    assert!(!registry.turn(TAB, "work", false));
    assert_eq!(registry.standing("work"), Some(warning(kind)));

    assert!(registry.turn(TAB, "work", true));
    assert!(!registry.turn(TAB, "work", true), "it was hidden before");
    assert_eq!(registry.standing("work"), None);
    // The next turn is a case of its own.
    call(&registry, 1, REPEATED, 80);
    assert!(registry.repeats(TAB, "work", 10).is_some());
}

/// An agent takes its task in the middle of a turn, with `ade event wait`.
#[test]
fn a_loop_before_the_task_is_told_only_when_it_goes_on_inside_it() {
    let registry = Registry::default();
    let kind = TaskWorkerWarningKind::Repeating;
    call(&registry, 1, REPEATED, 1);
    assert_eq!(registry.repeats(TAB, "work", 30), None);
    call(&registry, 1, 1, 31);
    let case = registry.repeats(TAB, "work", 30).unwrap();
    assert_eq!((case.count, case.since), (REPEATED + 1, 1));
    registry.told(TAB, ("task", "work"), case.case(), warning(kind));
    call(&registry, 1, 1, 41);
    assert_eq!(registry.repeats(TAB, "next", 40), None);
}

#[test]
fn the_oldest_command_without_a_result_is_the_one_that_runs() {
    let registry = Registry::default();
    let command = |id: &str, at| {
        Step::Call(Call {
            id: Some(id.into()),
            digest: Some([1; 32]),
            command: true,
            at,
        })
    };
    let result = |id: &str| Step::Result(id.into());
    registry.recorded(TAB, vec![command("a", 1), command("b", 2), command("c", 3)]);
    assert_eq!(registry.command_since(TAB), Some(1));
    registry.recorded(TAB, vec![result("a"), result("unknown")]);
    assert_eq!(registry.command_since(TAB), Some(2));
    registry.recorded(TAB, vec![Step::Turn]);
    assert_eq!(registry.command_since(TAB), None);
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
    call(&registry, 1, REPEATED, 1);
    assert!(registry.repeats(("tab", 2), "work", 0).is_none());
    registry.alive("tab", 1, 20);
    assert_eq!(registry.seen(("tab", 2)), (Some(10), Some(Left::Nothing)));
    assert_eq!(registry.seen(TAB), (None, None));
}
