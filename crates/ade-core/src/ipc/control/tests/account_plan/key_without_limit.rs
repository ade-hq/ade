use ade_platform::{Interaction, SecretKey, SecretValue};

use super::*;
use crate::store::Change;
use crate::wire::{
    account_keys::{AccountKey, AccountKeyState},
    accounts::AccountKind,
};

// The lifecycle cases cover how the durable marker is created. These cases start from
// that state without asking a vendor, so they exercise the ordinary managed launch routes.
fn mark_key_without_limit(core: &Core, account: &Account) {
    let service = core.service();
    let slot = Uuid::now_v7();
    let name = SecretKey {
        account: format!("account-key:{}:{slot}", account.id),
    };
    let synthetic = SecretValue::new(format!("stand-in-{}", Uuid::now_v7()).into_bytes()).unwrap();
    service
        .platform
        .secrets
        .set(&name, "Stand-in", &synthetic, Interaction::NotAllowed)
        .unwrap();
    let store = service.store_handle().unwrap();
    let mut store = store.lock().unwrap();
    let mut row = store.account(&account.id).unwrap().unwrap();
    row.account.kind = AccountKind::ApiKey;
    row.account.key = Some(AccountKey {
        state: AccountKeyState::Stored,
        added_at: row.account.created_at.clone(),
        checked_at: row.account.created_at.clone(),
        slot: Some(slot),
    });
    store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_cannot_start_on_an_owned_key_without_a_limit() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    mark_key_without_limit(&core, &pair.first);

    let response = start(&mut owner, &pair.project, "by-plan-without-limit").await;
    let candidates = response["error"]["details"]["candidates"].as_array();
    assert!(
        response["error"]["code"] == "no_account"
            && candidates.is_some_and(|candidates| candidates.iter().any(|candidate| {
                candidate["account_id"] == pair.first.id
                    && candidate["reasons"]
                        .as_array()
                        .is_some_and(|reasons| reasons.contains(&json!("key_spending_off")))
            })),
        "the plan must refuse an owned key without a limit"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_cannot_start_on_an_owned_key_without_a_limit() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let mut pm = core.capability(&launch).await.0;
    mark_key_without_limit(&core, &pair.second);

    let response = pm
        .mutation(
            "agent.start",
            json!({
                "project_id": pair.project,
                "role": {"key": "worker", "title": "Worker"},
                "client": "claude_code",
                "account_id": pair.second.id,
                "cwd": {"kind": "project"},
                "control": {"set": "worker"}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert!(
        response["error"]["code"] == "account_unusable"
            && response["error"]["details"]["reason"] == "key_spending_off",
        "an agent must not start on an owned key without a limit"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_cannot_land_on_an_owned_key_without_a_limit() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    stands_at_limit(
        &core,
        &pair,
        &mut peer,
        terminal,
        &launch,
        now() + 3_600_000,
    )
    .await;
    mark_key_without_limit(&core, &pair.second);

    let refused = owner
        .mutation(
            "account.move",
            json!({
                "terminal_id": terminal["id"],
                "expect_generation": terminal["generation"],
                "to_account_id": pair.second.id
            }),
            Uuid::now_v7(),
        )
        .await;
    assert!(
        refused["error"]["code"] == "account_unusable"
            && refused["error"]["details"]["reason"] == "key_spending_off",
        "a move must not land on an owned key without a limit"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_cannot_restart_on_an_owned_key_without_a_limit() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    reboot_policy(&mut owner, &started).await;
    mark_key_without_limit(&core, &pair.first);

    drop((peer, owner));
    core.restart();
    let mut owner = core.owner().await;
    let result = wait_recovery(&mut owner, &pair.project, &started, "failed").await;
    assert_eq!(
        result["reason"], "key_spending_off",
        "recovery must refuse an owned key without a limit"
    );
    assert_no_launch(&core);
}
