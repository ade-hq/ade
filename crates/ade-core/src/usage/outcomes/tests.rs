use rusqlite::params;

use super::*;
use crate::{
    usage::{fixture::Fixture, rates::RateTable},
    wire::usage::{UsageModelsFilter, UsagePeriod},
};

const HOUR: i64 = 3_600_000;
const AS_OF: i64 = 1_797_001_200_000;
const OPEN: i64 = AS_OF - 2 * HOUR;
const CLOSE: i64 = AS_OF - HOUR;

fn task(store: &Store, id: &str, kind: &str, opened: i64, closed: i64) {
    store.connection().execute(
        "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,close,created_by,
                            created_at,opened_at,updated_at,closed_at)
         VALUES (?1,'project',?1,?1,?2,'closed','merge',json_object('outcome','merged'),'{}',?3,?3,?4,?4)",
        params![id, kind, opened, closed],
    ).unwrap();
}

fn work(store: &Store, task_id: &str, assignment: &str) {
    store.connection().execute(
        "INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at,ended_at)
         VALUES (?1,?2,'worker','work',1,'{}',?3,?4)",
        params![assignment, task_id, OPEN, CLOSE],
    ).unwrap();
}

fn launch(store: &Store, assignment: &str, client: &str, model: Option<&str>) {
    store
        .connection()
        .execute(
            "INSERT INTO assignment_generations
             SELECT id,id,1,?2,?3,'[]',started_at,ended_at FROM task_assignments WHERE id=?1",
            params![assignment, client, model],
        )
        .unwrap();
}

fn usage(store: &Store, assignment: &str, model: &str, tokens: i64) {
    store.connection().execute(
        "INSERT INTO task_usage (assignment_id,terminal_id,generation,client,model,input_tokens,
                                 cache_read_tokens,cache_write_tokens,output_tokens)
         VALUES (?1,?1,1,'claude_code',?2,?3,5000,0,0)",
        params![assignment, model, tokens],
    ).unwrap();
}

fn codex_handover(store: &Store, model: Option<&str>) {
    task(store, "handover", "implementation", OPEN, CLOSE);
    work(store, "handover", "handover");
    usage(store, "handover", "handover-claude", 1_000);
    work(store, "handover", "handover-codex");
    let handover_at = OPEN + HOUR / 2;
    let db = store.connection();
    db.execute(
        "UPDATE task_assignments SET ended_at=?1 WHERE id='handover'",
        [handover_at],
    )
    .unwrap();
    db.execute(
        "UPDATE task_assignments SET continues_id='handover', cause='limit', attempt=2,
         role_id='successor', started_at=?1 WHERE id='handover-codex'",
        [handover_at],
    )
    .unwrap();
    launch(store, "handover", "claude_code", Some("handover-claude"));
    launch(store, "handover-codex", "codex", model);
}

fn review(store: &Store, task_id: &str, round: u32, at: i64, verdict: &str) -> String {
    let id = format!("{task_id}-review-{round}");
    store
        .connection()
        .execute(
            "INSERT INTO review_receipts (id,task_id,assignment_id,round,subject,by_actor,vendors,
                                      author_vendors,verdict,report_id,at)
         VALUES (?1,?2,?2,?3,'{}','{}','[]','[]',?4,'report',?5)",
            params![id, task_id, round, verdict, at],
        )
        .unwrap();
    id
}

fn result(fixture: &Fixture, project: &str) -> UsageModelsResult<UsageModelOutcomes> {
    let args = UsageModelsArgs {
        period: UsagePeriod::Day,
        filter: Some(UsageModelsFilter {
            project_id: project.into(),
        }),
    };
    fixture.with(|store| {
        let baseline = spend::models(store, &RateTable::shipped().0, &args, AS_OF).unwrap();
        add_outcomes(store, &args, AS_OF, baseline).unwrap()
    })
}

fn model<'a>(result: &'a UsageModelsResult<UsageModelOutcomes>, name: &str) -> &'a UsageModelRow {
    result
        .models
        .iter()
        .find(|row| row.model.as_deref() == Some(name))
        .unwrap()
}

#[test]
fn credit_uses_ninety_percent_or_agreeing_launches_and_counts_unassigned_credit() {
    let fixture = Fixture::new();
    fixture.project("project", 0, false);
    fixture.project("other", 0, false);
    fixture.with(|store| {
        for id in [
            "89",
            "90",
            "launch",
            "replaced",
            "unknown",
            "outside",
            "same-model",
        ] {
            task(store, id, "implementation", OPEN, CLOSE);
            work(store, id, id);
        }
        usage(store, "89", "almost", 89);
        usage(store, "89", "helper", 11);
        usage(store, "90", "primary", 90);
        usage(store, "90", "helper", 10);
        launch(store, "launch", "codex", Some("codex-model"));
        launch(store, "replaced", "codex", Some("old-model"));
        work(store, "replaced", "takeover");
        launch(store, "takeover", "codex", Some("new-model"));
        launch(store, "unknown", "codex", None);
        launch(store, "outside", "codex", Some("codex-model"));
        // A launch alias on a generation with recorded usage does not compete with that usage.
        launch(store, "90", "claude_code", Some("primary-alias"));
        codex_handover(store, Some("handover-codex"));
        // A successor on the same model keeps the task attributed to that model.
        usage(store, "same-model", "primary", 300);
        work(store, "same-model", "primary-continuation");
        launch(
            store,
            "primary-continuation",
            "claude_code",
            Some("primary"),
        );
        store
            .connection()
            .execute("UPDATE tasks SET project_id='other' WHERE id='outside'", [])
            .unwrap();
    });
    let answer = result(&fixture, "project");
    let UsageModelOutcomes::Available(outcomes) = &answer.outcomes else {
        panic!()
    };
    assert_eq!(
        (outcomes.closed, outcomes.mixed, outcomes.unattributed),
        (7, 3, 1)
    );
    assert_eq!(answer.models.len(), 2);
    let primary = model(&answer, "primary").tasks.as_ref().unwrap();
    assert_eq!(
        (primary.closed, primary.counted_tokens_per_task),
        (2, Some(200))
    );
    let codex = model(&answer, "codex-model");
    assert_eq!(codex.client, AccountClient::Codex);
    assert_eq!(codex.measures.sessions, 0);
    let sample = codex.tasks.as_ref().unwrap();
    assert_eq!((sample.closed, sample.counted_tokens_per_task), (1, None));
}

#[test]
fn a_codex_successor_without_a_model_makes_claude_work_mixed() {
    let fixture = Fixture::new();
    fixture.project("project", 0, false);
    fixture.with(|store| codex_handover(store, None));

    let answer = result(&fixture, "project");
    let UsageModelOutcomes::Available(outcomes) = &answer.outcomes else {
        panic!()
    };
    assert_eq!(
        (outcomes.closed, outcomes.mixed, outcomes.unattributed),
        (1, 1, 0)
    );
    assert!(answer.models.is_empty());
}

#[test]
fn a_failed_claude_start_under_an_alias_preserves_credit_for_the_retry() {
    let fixture = Fixture::new();
    fixture.project("project", 0, false);
    fixture.with(|store| {
        task(store, "task", "implementation", OPEN, CLOSE);
        work(store, "task", "failed");
        work(store, "task", "retry");
        let db = store.connection();
        db.execute(
            "UPDATE task_assignments SET ended_at=?1,
             end=json_object('reason','start_failed','at',?2) WHERE id='failed'",
            params![OPEN + 1, crate::supervisor::timestamp(OPEN + 1)],
        )
        .unwrap();
        db.execute(
            "UPDATE task_assignments SET attempt=2, started_at=?1 WHERE id='retry'",
            [OPEN + 2],
        )
        .unwrap();
        launch(store, "failed", "claude_code", Some("opus"));
        launch(store, "retry", "claude_code", Some("opus"));
        usage(store, "retry", "claude-opus-5-5", 1_000);
    });

    let answer = result(&fixture, "project");
    let UsageModelOutcomes::Available(outcomes) = &answer.outcomes else {
        panic!()
    };
    assert_eq!(
        (outcomes.closed, outcomes.mixed, outcomes.unattributed),
        (1, 0, 0)
    );
    let sample = model(&answer, "claude-opus-5-5").tasks.as_ref().unwrap();
    assert_eq!(
        (sample.closed, sample.counted_tokens_per_task),
        (1, Some(1_000))
    );
}

#[test]
fn rating_thresholds_apply_to_each_kind_and_only_independent_first_reviews_count() {
    let fixture = Fixture::new();
    fixture.project("project", 0, false);
    fixture.with(|store| {
        for (name, kind, closed, known) in [
            ("small", "implementation", 9, 9),
            ("ten", "implementation", 10, 8),
            ("coverage", "routine", 100, 79),
            ("coverage", "critical", 100, 80),
        ] {
            for i in 0..closed {
                let id = format!("{name}-{kind}-{i}");
                task(store, &id, kind, OPEN, CLOSE);
                work(store, &id, &id);
                launch(store, &id, "codex", Some(name));
                if i < known {
                    let verdict = if i == 0 { "changes" } else { "approve" };
                    let receipt = review(store, &id, 1, OPEN + 1, verdict);
                    if i == 0 {
                        store
                            .connection()
                            .execute(
                                "INSERT INTO fix_verifications VALUES (?1,?2,?3,'{}','report',?4)",
                                params![format!("{id}-fix"), id, receipt, OPEN + 2],
                            )
                            .unwrap();
                    }
                }
            }
        }
    });
    let answer = result(&fixture, "project");
    let small = model(&answer, "small").tasks.as_ref().unwrap();
    assert_eq!((small.closed, small.rating), (9, UsageTaskRating::TooFew));
    let ten = model(&answer, "ten").tasks.as_ref().unwrap();
    assert_eq!(
        (ten.closed, ten.known_first_review, ten.rating),
        (10, 8, UsageTaskRating::Shown)
    );
    assert_eq!((ten.passed_first_review, ten.sent_back), (7, 1));
    let kinds = model(&answer, "coverage").task_kinds.as_ref().unwrap();
    assert_eq!(kinds.len(), 2);
    assert_eq!(
        (
            kinds[0].kind,
            kinds[0].measures.known_first_review,
            kinds[0].measures.rating
        ),
        (TaskKind::Critical, 80, UsageTaskRating::Shown)
    );
    assert_eq!(
        (
            kinds[1].kind,
            kinds[1].measures.known_first_review,
            kinds[1].measures.rating
        ),
        (TaskKind::Routine, 79, UsageTaskRating::LowCoverage)
    );
}

#[test]
fn reopened_tasks_sample_only_the_last_close_and_its_first_review() {
    let fixture = Fixture::new();
    fixture.project("project", 0, false);
    fixture.with(|store| {
        task(store, "reopened", "design", OPEN, CLOSE);
        work(store, "reopened", "reopened");
        launch(store, "reopened", "codex", Some("model"));
        review(store, "reopened", 1, OPEN - 2, "approve");
        review(store, "reopened", 2, OPEN + 2, "changes");
        store
            .connection()
            .execute_batch(
                "UPDATE tasks SET earlier_closes='[{},{}]' WHERE id='reopened';
             INSERT INTO task_events (task_id,project_id,kind,by_actor,at)
             SELECT id, project_id, 'reopened', '{}', opened_at FROM tasks WHERE id='reopened'
             UNION ALL SELECT id, project_id, 'reopened', '{}', opened_at-10 FROM tasks WHERE id='reopened';
             INSERT INTO task_events (task_id,project_id,kind,by_actor,at)
             SELECT id, project_id, 'regression', '{}', opened_at FROM tasks WHERE id='reopened'
             UNION ALL SELECT id, project_id, 'regression', '{}', opened_at-10 FROM tasks WHERE id='reopened';",
            )
            .unwrap();
        for id in ["open-again", "last-close-outside", "abandoned"] {
            task(store, id, "design", OPEN, CLOSE);
            work(store, id, id);
            launch(store, id, "codex", Some("model"));
        }
        store
            .connection()
            .execute_batch(
                "UPDATE tasks SET state='open', closed_at=NULL WHERE id='open-again';
             UPDATE tasks SET closed_at=0, earlier_closes='[{}]' WHERE id='last-close-outside';
             UPDATE tasks SET close=json_object('outcome','abandoned') WHERE id='abandoned';",
            )
            .unwrap();
    });
    let answer = result(&fixture, "project");
    let sample = model(&answer, "model").tasks.as_ref().unwrap();
    assert_eq!(
        (sample.closed, sample.reopened, sample.regressions),
        (1, 1, 2)
    );
    assert_eq!(
        (
            sample.known_first_review,
            sample.passed_first_review,
            sample.sent_back
        ),
        (1, 0, 1)
    );
}
