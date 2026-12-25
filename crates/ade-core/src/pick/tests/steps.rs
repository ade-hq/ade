//! The reviewer of a task is picked by the step in force for it (strictness.md 2).

use super::*;

#[test]
fn a_review_follows_the_step_of_its_task() {
    let fixture = review_fixture();
    let policy = json!({
        "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"vendor",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    });
    let fast = json!({"step":"fast","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    let review = |change: &str| {
        execute(&fixture, change);
        decide(&fixture, Kind::Review, review_inputs(REVIEWER))
    };

    // The policy asks for another maker than the author's and gives two rounds.
    let decision = review(&format!(
        "UPDATE tasks SET head = 'aaaa', max_review_rounds = NULL;
         UPDATE projects SET task_policy = '{policy}'"
    ));
    assert_eq!(outcome(&decision), SOL_1);
    assert_eq!(decision.excluded_makers, [TaskVendor::Anthropic]);

    // "Fast" is content with another session, and has one round.
    let decision = review(&format!("UPDATE tasks SET strictness = '{fast}'"));
    assert!(decision.excluded_makers.is_empty(), "{decision:?}");
    let decision = review(&format!(
        "INSERT INTO review_receipts (id, task_id, assignment_id, round, subject, by_actor,
           vendors, author_vendors, verdict, report_id, at)
         VALUES ('r1', '{TASK}', 'first', 1, '{{}}', '{{}}', '[]', '[]', 'changes', 'x', 5)"
    ));
    assert_eq!(outcome(&decision), "refused round_limit");

    let decision = review("UPDATE tasks SET strictness = NULL");
    assert_eq!(outcome(&decision), SOL_1);
}
