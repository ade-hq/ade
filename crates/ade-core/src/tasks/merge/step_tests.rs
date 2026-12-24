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

#[test]
fn a_merge_goes_into_one_branch() {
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
    for (id, key, letter) in [(LOWER, "SHOP-1", "a"), (UPPER, "SHOP-2", "b")] {
        let head = letter.repeat(40);
        execute(&format!(
            "INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
               created_at, opened_at, updated_at, head)
             VALUES ('{id}', '{PROJECT}', '{key}', 'Task', 'implementation', 'open', 'pm',
               '{{\"kind\":\"owner\"}}', 0, 0, 0, '{head}')"
        ));
    }
    let goes_to = |id: &str, branch: &str| {
        let target = json!({"branch":branch,"remote":null});
        execute(&format!(
            "UPDATE tasks SET target = '{target}' WHERE id = '{id}'"
        ));
    };
    let load = |ids: &[&str]| {
        let ids: Vec<_> = ids.iter().map(|id| (*id).to_owned()).collect();
        fixture.with(|store| {
            Input::load(store, &Caller::Owner, "merge.check", PROJECT, &ids, None)
                .map(|input| input.target.branch)
        })
    };
    let refused = |ids: &[&str]| {
        let refused = load(ids).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert_eq!(refused.details["reason"], "other_target");
        let targets = refused.details["targets"].as_array().unwrap().iter();
        targets
            .map(|target| target["branch"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(load(&[LOWER, UPPER]).unwrap(), "main");

    goes_to(LOWER, "try");
    assert_eq!(refused(&[LOWER, UPPER]), ["try", "main"]);
    assert_eq!(load(&[LOWER]).unwrap(), "try");
    assert_eq!(load(&[UPPER]).unwrap(), "main");
    goes_to(UPPER, "try");
    assert_eq!(load(&[LOWER, UPPER]).unwrap(), "try");

    // One commit cannot be on its way to two branches, also when only one task is merged.
    execute(&format!(
        "UPDATE tasks SET head = (SELECT head FROM tasks WHERE id = '{LOWER}')"
    ));
    assert_eq!(load(&[LOWER]).unwrap(), "try");
    goes_to(UPPER, "main");
    assert_eq!(refused(&[LOWER]), ["try", "main"]);
    execute(&format!(
        "UPDATE tasks SET state = 'closed', closed_at = 1 WHERE id = '{UPPER}'"
    ));
    assert_eq!(load(&[LOWER]).unwrap(), "try");
}
