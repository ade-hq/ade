use super::*;
use crate::{
    usage::fixture::{AccountSpec, Fixture, reading, window},
    wire::accounts::{LimitSource, LimitVerdict},
};

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";
const TASK: &str = "0198c000-0000-7000-8000-0000000000b1";

/// Event: Gemini wrote the work, and the same Antigravity account gives Claude too.
#[test]
fn a_step_finds_the_makers_of_the_models_and_a_policy_by_hand_those_of_the_clients() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    let mut antigravity = AccountSpec::new("agy-1", AccountClient::Antigravity, 1);
    let groups = ["Gemini Models.weekly", "Claude and GPT models.weekly"];
    let windows = groups.map(|name| window(name, Some(1.0), None));
    antigravity.reading = Some(reading(
        LimitSource::AgyUsage,
        1,
        LimitVerdict::Room,
        windows.into(),
    ));
    fixture.account(antigravity);
    let policy = json!({
        "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"vendor",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    });
    let found = |change: &str| {
        fixture.with(|store| {
            store.connection().execute_batch(change).unwrap();
            let reference = TaskRef::Id {
                task_id: TASK.into(),
            };
            let task = store.task(&reference).unwrap().unwrap();
            let found = candidates(store, &task, &[TaskVendor::Google]).unwrap();
            found.into_iter().map(|one| one.vendor).collect::<Vec<_>>()
        })
    };
    let by_hand = format!(
        "UPDATE projects SET agent_mode = 'team', task_policy = '{policy}';
         INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
           created_at, opened_at, updated_at)
         VALUES ('{TASK}', '{PROJECT}', 'SHOP-1', 'Task', 'implementation', 'open', 'pm',
           '{{\"kind\":\"owner\"}}', 0, 0, 0)"
    );
    assert!(found(&by_hand).is_empty());
    let step = json!({"step":"careful","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    let careful = format!("UPDATE projects SET strictness = '{step}'");
    assert_eq!(found(&careful), [TaskVendor::Anthropic]);
}
