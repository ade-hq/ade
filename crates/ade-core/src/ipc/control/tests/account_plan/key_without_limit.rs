use ade_platform::{Interaction, SecretKey, SecretValue};

use super::*;
use crate::store::Change;
use crate::wire::{
    account_keys::{AccountKey, AccountKeyState},
    accounts::AccountKind,
};

// The lifecycle cases cover how the durable marker is created. These cases start from
// that state without asking a vendor, so they exercise the ordinary managed launch routes.
pub(super) fn mark_key_without_limit(core: &Core, account: &Account) -> SecretKey {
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
        previous_key_use: None,
        cleanup_pending: false,
        cleanup_op_id: None,
        slot: Some(slot),
        replaced_at: None,
        check_requested_at: None,
        check_accepted_at: None,
    });
    store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
    name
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
async fn an_existing_generation_cannot_resume_on_an_owned_key_without_a_limit() {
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
    let _peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    mark_key_without_limit(&core, &pair.first);
    let mut resume = stop(&started);
    resume["session"] = json!("resume");
    let refused = owner
        .mutation("agent.relaunch", resume, Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "key_spending_off",
        "{refused}"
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_waits_for_its_locked_key_even_with_another_account_available() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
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
    core.machine.lock_secrets(true);

    drop((peer, owner));
    core.restart();
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let response = owner
            .req("role.list", json!({"project_id": pair.project}))
            .await;
        let role = &ok(&response)["roles"][0];
        assert_no_launch(&core);
        if role["recovery"]["waiting"] == "key_locked" {
            break;
        }
        assert!(
            Instant::now() < until,
            "recovery did not name the locked key store: {role}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    {
        let shared = core.service().store_handle().unwrap();
        let _held = shared.lock().unwrap();
        let sql = "UPDATE recovery_episodes SET deadline_at = ?1, due_at = ?1
                   WHERE closed_at IS NULL AND role_id = ?2";
        let role = started["role"]["id"].as_str().unwrap();
        assert_eq!(core.db().execute(sql, params![now() - 1, role]).unwrap(), 1);
    }
    let result = wait_recovery(&mut owner, &pair.project, &started, "failed").await;
    assert_eq!(result["reason"], "key_locked");
    assert_no_launch(&core);
    assert_eq!(core.machine.prompts_shown(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_records_the_move_when_its_key_is_missing() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
    let (started, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    let key = mark_key_without_limit(&core, &pair.first);
    assert!(
        core.service()
            .platform
            .secrets
            .delete(&key, Interaction::NotAllowed)
            .unwrap()
    );
    approve_claude_copy(&core, &pair.project, &[&pair.second]);

    drop((peer, owner));
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let terminal = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &terminal, &successor, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    let history = owner
        .req(
            "role.recovery.history",
            json!({"role_id": started["role"]["id"]}),
        )
        .await;
    assert!(
        ok(&history)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["kind"] == "attempt" && entry["account_id"] == pair.second.id)
    );
    assert_no_launch(&core);
}

/// The same scene without the person's consent to copy the conversation to the other account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_from_a_missing_key_waits_for_the_consent_to_copy_the_conversation() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        true,
    );
    let (started, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    let key = mark_key_without_limit(&core, &pair.first);
    assert!(
        core.service()
            .platform
            .secrets
            .delete(&key, Interaction::NotAllowed)
            .unwrap()
    );

    drop((peer, owner));
    core.restart();
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    let recovery = loop {
        let response = owner
            .req("role.list", json!({"project_id": pair.project}))
            .await;
        let role = &ok(&response)["roles"][0];
        assert_no_launch(&core);
        if role["recovery"]["waiting"] == "claude_copy_approval" {
            break role["recovery"].clone();
        }
        assert!(
            Instant::now() < until,
            "recovery did not say that it waits for the consent: {role}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(recovery["state"], "waiting", "{recovery}");
    assert_eq!(recovery["waiting_account_id"], pair.second.id, "{recovery}");
    assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
    assert_no_launch(&core);
}
