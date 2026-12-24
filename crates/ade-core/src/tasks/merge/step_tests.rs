//! What a merge of several tasks asks for (strictness.md 3).

use super::*;
use crate::usage::fixture::Fixture;

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";
const LOWER: &str = "0198c000-0000-7000-8000-0000000000b1";
const UPPER: &str = "0198c000-0000-7000-8000-0000000000b2";
const OUTSIDE: &str = "0198c000-0000-7000-8000-0000000000b3";

#[test]
fn a_merge_asks_for_the_checks_of_its_strictest_task() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    let execute = |sql: &str| fixture.with(|store| store.connection().execute_batch(sql).unwrap());
    let policy = json!({
        "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"role",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    });
    execute(&format!(
        "UPDATE projects SET agent_mode = 'team', task_policy = '{policy}'"
    ));
    let offers = |id: &str, key: &str, letter: &str| {
        let head = letter.repeat(40);
        execute(&format!(
            "INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
               created_at, opened_at, updated_at, head)
             VALUES ('{id}', '{PROJECT}', '{key}', 'Task', 'implementation', 'open', 'pm',
               '{{\"kind\":\"owner\"}}', 0, 0, 0, '{head}')"
        ));
    };
    let choose = |id: &str, step: &str| {
        let chosen = json!({"step":step,"by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
        execute(&format!(
            "UPDATE tasks SET strictness = '{chosen}' WHERE id = '{id}'"
        ));
    };
    let asked = || {
        let ids = [LOWER.to_owned(), UPPER.to_owned()];
        fixture.with(|store| {
            Input::load(store, &Caller::Owner, "merge.check", PROJECT, &ids, None)
                .unwrap()
                .ci
        })
    };
    offers(LOWER, "SHOP-1", "a");
    offers(UPPER, "SHOP-2", "b");
    assert_eq!(asked(), TaskCiChecks::None);

    choose(LOWER, "careful");
    assert_eq!(asked(), TaskCiChecks::All);
    choose(UPPER, "draft");
    assert_eq!(asked(), TaskCiChecks::All);
    choose(LOWER, "draft");
    assert_eq!(asked(), TaskCiChecks::None);

    // The commit that is merged is offered by a stricter task outside the merge too.
    offers(OUTSIDE, "SHOP-3", "b");
    choose(OUTSIDE, "careful");
    assert_eq!(asked(), TaskCiChecks::All);
}
