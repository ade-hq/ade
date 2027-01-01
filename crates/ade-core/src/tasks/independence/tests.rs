use ade_platform::{Interaction, SecretKey, SecretValue};

use super::*;
use crate::{
    store::Change,
    usage::fixture::{AccountSpec, Fixture, reading, window},
    wire::{
        account_keys::{AccountKey, AccountKeyState},
        accounts::{AccountKind, LimitSource, LimitVerdict},
        common::AuthScheme,
    },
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

/// A linked key with a stored stand-in, whose spending terms are `terms` (restored, replaced,
/// limit in cents, period).
fn linked_key_without_spending(fixture: &Fixture, id: &'static str, terms: &str) {
    fixture.account(AccountSpec::new(id, AccountClient::ClaudeCode, 1));
    let slot = Uuid::now_v7();
    let name = SecretKey {
        account: format!("account-key:{id}:{slot}"),
    };
    let stand_in = SecretValue::new(format!("stand-in-{}", Uuid::now_v7()).into_bytes()).unwrap();
    (fixture.service.platform.secrets)
        .set(&name, "Stand-in", &stand_in, Interaction::NotAllowed)
        .unwrap();
    let store = fixture.service.store_handle().unwrap();
    let mut store = store.lock().unwrap();
    let mut row = store.account(id).unwrap().unwrap();
    row.account.kind = AccountKind::ApiKey;
    row.account.key = Some(AccountKey {
        state: AccountKeyState::Stored,
        added_at: row.account.created_at.clone(),
        checked_at: row.account.created_at.clone(),
        previous_key_use: None,
        cleanup_pending: false,
        cleanup_op_id: None,
        slot: Some(slot),
        replaced_at: None,
        check_requested_at: None,
        check_accepted_at: None,
    });
    store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
    store
        .connection()
        .execute(
            &format!(
                "INSERT INTO account_spending
                   (account_id, revision, enabled, restored, replaced, limit_minor, period, key_slot)
                 VALUES (?1, 1, 0, {terms}, ?2)"
            ),
            [id, slot.to_string().as_str()],
        )
        .unwrap();
}

/// Event: a restore from a copy switched spending off on one linked key and a changed key on
/// another, and both stand among the accounts of another maker than the author's.
///
/// This store stands without an agent program, so the third account is left out as not installed.
/// What the case holds of it is that the reading went on past both keys and gave it no reason of
/// theirs; an account that can really start stands in
/// `a_restored_and_a_replaced_key_do_not_hide_a_usable_account_from_the_reviewer_pool`.
#[test]
fn a_pool_with_a_restored_and_a_replaced_key_shows_both_as_key_spending_off() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    linked_key_without_spending(&fixture, "key-restored", "1, 0, NULL, NULL");
    linked_key_without_spending(&fixture, "key-replaced", "0, 1, 2000, 'month'");
    fixture.account(AccountSpec::new("agy-1", AccountClient::Antigravity, 2));
    let policy = json!({
        "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"vendor",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    });
    let task = fixture.with(|store| {
        let by_hand = format!(
            "UPDATE projects SET agent_mode = 'team', task_policy = '{policy}';
             INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
               created_at, opened_at, updated_at)
             VALUES ('{TASK}', '{PROJECT}', 'SHOP-1', 'Task', 'implementation', 'open', 'pm',
               '{{\"kind\":\"owner\"}}', 0, 0, 0)"
        );
        store.connection().execute_batch(&by_hand).unwrap();
        let reference = TaskRef::Id {
            task_id: TASK.into(),
        };
        store.task(&reference).unwrap().unwrap()
    });
    let owner: Principal =
        serde_json::from_value(json!({"kind": PrincipalKind::Owner, "via": AuthScheme::Peer}))
            .unwrap();

    let pool = match Pool::read(&fixture.service, &owner, &task, &[TaskVendor::Openai]) {
        Ok(pool) => pool,
        Err(refusal) => panic!(
            "a key without spending refused the whole pool: {:?}",
            refusal.details
        ),
    };
    let mut shown: Vec<_> = (pool.excluded().iter())
        .map(|item| (item.account_id.as_str(), item.reason))
        .collect();
    shown.sort_unstable_by_key(|(id, _)| *id);
    assert_eq!(
        shown,
        [
            ("agy-1", TaskSameMakerPoolItemReason::ClientNotInstalled),
            ("key-replaced", TaskSameMakerPoolItemReason::KeySpendingOff),
            ("key-restored", TaskSameMakerPoolItemReason::KeySpendingOff),
        ]
    );
}
