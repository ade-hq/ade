use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::{HOUR_MS, notices};

pub(super) async fn with_extra_usage() -> (Core, Arc<Vendor>, Client, Pair) {
    let fixture = with_pair(looks_often("reading_min_interval_ms = 1\n")).await;
    fixture.1.updated.store(true, Ordering::SeqCst);
    fixture
}

pub(super) async fn extra_usage_for(
    vendor: &Vendor,
    owner: &mut Client,
    account: &Account,
    enabled: bool,
) {
    let before = vendor.asked_of(account);
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), enabled);
    ok(&owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await);
    assert!(vendor.asked_of(account) > before);
}

async fn plan_start(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    enabled: bool,
) -> (Client, Value) {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let _peer = verified_claude(core, &started["terminal"], &launch, false).await;
    let (caller, _) = core.capability(&launch).await;
    let target = &pair.second;
    let answer = if enabled { "none" } else { "unknown" };
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id, "overage":answer}),
        )
        .await);
    plan(core, &pair.project, &[(target, None)], &[], false);
    (
        caller,
        json!({
            "project_id":pair.project, "client":"claude_code",
            "role":{"key":"new-worker","title":"New worker"},
            "cwd":{"kind":"project"}, "control":{"set":"worker"},
        }),
    )
}

async fn tries_plan_start(enabled: bool) {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
    let (mut caller, args) = plan_start(&core, &mut owner, &pair, enabled).await;
    extra_usage_for(&vendor, &mut owner, &pair.second, enabled).await;
    let response = caller.mutation("agent.start", args, Uuid::now_v7()).await;
    if enabled {
        assert_eq!(response["error"]["code"], "no_account", "{response}");
        assert_no_launch(&core);
        assert_eq!(notices(&core, &pair.second), 1);
    } else {
        assert_account(ok(&response), &pair.second);
        assert_home(&last_launch(&core), &pair.second);
        assert_eq!(notices(&core, &pair.second), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_off_in_the_full_reply_allows_the_plan_to_start_an_agent() {
    tries_plan_start(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_on_in_the_full_reply_refuses_the_plan_start_and_notifies_once() {
    tries_plan_start(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_counts_an_old_no_until_a_check_fails_but_still_asks_before_starting() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
    let (mut caller, args) = plan_start(&core, &mut owner, &pair, false).await;
    let account = &pair.second;
    let mut window = directory_test_picker(&core).await;
    let preview = json!({"project_id":pair.project, "target":"automatic_accounts"});
    let age_charge_answer = || {
        under_lock(&core, || {
            let changed = core.db().execute(
                "UPDATE accounts SET extra_charge_evidence = json_set(
                    extra_charge_evidence, '$.program.at', ?1
                 ) WHERE id = ?2",
                params![now() - 6 * MINUTE, account.id],
            );
            assert_eq!(changed.unwrap(), 1);
        });
    };

    extra_usage_for(&vendor, &mut owner, account, false).await;
    age_charge_answer();
    let before = vendor.asked_of(account);
    let response = window.req("account.plan.preview", preview.clone()).await;
    let row = &ok(&response)["automatic_accounts"][0];
    assert_eq!(row["account_id"], account.id, "{row}");
    assert!(
        row["reason"].is_null(),
        "the summary must count the old no: {row}"
    );
    assert!(row["charge_note"].is_null(), "{row}");
    assert_eq!(vendor.asked_of(account), before, "the summary is read only");

    vendor.extra_usage.lock().unwrap().remove(&account.home);
    *vendor.five_hour.lock().unwrap() = None;
    ok(&owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await);
    assert_eq!(vendor.asked_of(account), before + 1);
    let listed = owner.req("account.list", json!({})).await;
    let stored = ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .unwrap();
    assert_eq!(stored["extra_charges"]["last_known"]["check_failed"], true);
    let response = window.req("account.plan.preview", preview.clone()).await;
    let row = &ok(&response)["automatic_accounts"][0];
    assert_eq!(row["account_id"], account.id, "{row}");
    assert_eq!(row["reason"], "metered", "{row}");
    assert_eq!(row["charge_note"], "unchecked", "{row}");

    extra_usage_for(&vendor, &mut owner, account, false).await;
    age_charge_answer();
    let before = vendor.asked_of(account);
    let response = window.req("account.plan.preview", preview).await;
    assert!(ok(&response)["automatic_accounts"][0]["reason"].is_null());
    assert_eq!(vendor.asked_of(account), before);
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), true);
    let response = caller.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(vendor.asked_of(account), before + 1, "{response}");
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert_no_launch(&core);
    assert_eq!(notices(&core, account), 1);
}

async fn tries_reboot(enabled: bool) {
    if !has_a_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = with_extra_usage().await;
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
    let terminal = &started["terminal"];
    let peer = verified_claude(&core, terminal, &launch, false).await;
    reboot_policy(&mut owner, &started).await;
    if !enabled {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":pair.first.id, "overage":"unknown"}),
            )
            .await);
    }
    let before = vendor.asked_of(&pair.first);
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(pair.first.home.clone(), enabled);
    let service = core.service();
    let id = pair.first.id.clone();
    tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).unwrap())
        .await
        .unwrap();
    assert!(vendor.asked_of(&pair.first) > before);
    drop(peer);
    core.restart();
    if enabled {
        wait("reboot refused on the account with extra charges", || {
            let reason: String = core
                .db()
                .query_row(
                    "SELECT reason FROM recovery_history
                 WHERE role_id = ?1 AND reason = 'metered' LIMIT 1",
                    [started["role"]["id"].as_str().unwrap()],
                    |row| row.get(0),
                )
                .ok()?;
            (reason == "metered").then_some(())
        })
        .await;
        assert!(terminal_generation(&core, terminal, 2).is_none());
        assert_no_launch(&core);
        assert_eq!(notices(&core, &pair.first), 1);
    } else {
        let next = last_launch(&core);
        assert_resume(&next, &pair.first, &launch);
        let resumed = json!({"id":terminal["id"], "generation":2});
        let _peer = verified_claude(&core, &resumed, &next, true).await;
        assert_eq!(notices(&core, &pair.first), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_off_in_the_full_reply_allows_a_return_after_restart() {
    tries_reboot(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_on_in_the_full_reply_refuses_a_return_after_restart_and_notifies_once() {
    tries_reboot(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_renews_an_expired_extra_charge_refusal_before_ending_the_try() {
    if !has_a_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = with_extra_usage().await;
    let account = &pair.first;
    plan(&core, &pair.project, &[(account, None)], &[], false);
    let (started, launch) = core
        .launch(&mut owner, &pair.project, &account.id, "worker", "worker")
        .await;
    let peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    reboot_policy(&mut owner, &started).await;

    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), true);
    let service = core.service();
    let id = account.id.clone();
    tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).unwrap())
        .await
        .unwrap();
    assert_eq!(notices(&core, account), 1);
    under_lock(&core, || {
        let changed = core.db().execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(
                extra_charge_evidence, '$.program.at', ?1
             ) WHERE id = ?2",
            params![now() - 6 * MINUTE, account.id],
        );
        assert_eq!(changed.unwrap(), 1);
    });
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), false);
    let before = vendor.asked_of(account);
    drop(peer);
    core.restart();

    assert_resume(&last_launch(&core), account, &launch);
    assert!(vendor.asked_of(account) > before);
    assert_eq!(notices(&core, account), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_switch_that_turns_on_after_admission_stops_the_spawn() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
    let (mut caller, args) = plan_start(&core, &mut owner, &pair, false).await;
    extra_usage_for(&vendor, &mut owner, &pair.second, false).await;
    let spawn = core.service().account_lock(&pair.second.id);
    let (locked, waiting) = tokio::sync::oneshot::channel();
    let (release, held) = tokio::sync::oneshot::channel::<()>();
    let gate = tokio::task::spawn_blocking(move || {
        let _guard = spawn.lock().unwrap();
        locked.send(()).unwrap();
        let _ = held.blocking_recv();
    });
    waiting.await.unwrap();
    let start =
        tokio::spawn(async move { caller.mutation("agent.start", args, Uuid::now_v7()).await });
    wait("the admitted generation before the process starts", || {
        let admitted: bool = core
            .db()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM generations g JOIN terminals t ON t.id = g.terminal_id
                           JOIN roles r ON r.id = t.role_id WHERE r.key = 'new-worker'
                           AND g.state = 'spawning')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        admitted.then_some(())
    })
    .await;
    let before = vendor.asked_of(&pair.second);
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(pair.second.home.clone(), true);
    // The admitted generation is already counted as live. Read beside it while spawn is held.
    let service = core.service();
    let id = pair.second.id.clone();
    tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).unwrap())
        .await
        .unwrap();
    assert_eq!(vendor.asked_of(&pair.second), before + 1);
    assert_eq!(notices(&core, &pair.second), 1);
    release.send(()).unwrap();
    gate.await.unwrap();
    let refused = start.await.unwrap();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&core);
    assert_eq!(notices(&core, &pair.second), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirming_a_replacement_back_to_the_plan_renews_its_expired_answer() {
    if !has_a_probe() {
        return;
    }
    const FRESH_MS: i64 = 3_000;
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("reading_min_interval_ms = 1\nlimit_fresh_ms = {FRESH_MS}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    pack_git(&core, true);
    vendor.updated.store(true, Ordering::SeqCst);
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
    idle(&core, &mut peer, terminal, &launch).await;
    pair.first.reading(&core, 100, now() + HOUR_MS);
    extra_usage_for(&vendor, &mut owner, &pair.second, false).await;
    let response = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":started["role"]["id"], "expect_generation":1,
                "by_plan":true, "session":"new", "expect_account_id":pair.second.id,
                "handover":{"note":"skip", "confirm":true},
            }),
            Uuid::now_v7(),
        )
        .await;
    let handover = &ok(&response)["handover"];
    assert_eq!(handover["phase"], "confirming", "{response}");
    assert_eq!(handover["to"]["account_id"], pair.second.id, "{response}");
    let service = core.service();
    let checked = service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .account(&pair.second.id)
        .unwrap()
        .unwrap()
        .charges
        .evidence
        .program
        .unwrap()
        .at;
    wait("the replacement's answer has expired", || {
        (now() > checked + FRESH_MS).then_some(())
    })
    .await;
    // The pack is built after the outgoing generation ends. Confirmation has yet to spawn.
    let current: (String, i64) = core
        .db()
        .query_row(
            "SELECT state, generation FROM terminals WHERE id = ?1",
            [terminal["id"].as_str().unwrap()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(current, ("exited".into(), 1));
    assert_no_launch(&core);
    let before = vendor.asked_of(&pair.second);

    let confirm = json!({
        "role_id":started["role"]["id"], "handover_id":handover["id"],
        "action":"start", "pack_sha256":handover["pack_sha256"],
    });
    let confirmation = tokio::spawn(async move {
        owner
            .mutation("agent.handover_confirm", confirm, Uuid::now_v7())
            .await
    });
    wait("confirmation asks the account it showed", || {
        (vendor.asked_of(&pair.second) > before || confirmation.is_finished()).then_some(())
    })
    .await;
    assert_eq!(vendor.asked_of(&pair.second), before + 1);
    let replacement = last_launch(&core);
    assert_home(&replacement, &pair.second);
    let current = json!({"id":terminal["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &replacement, false).await;
    ok(&confirmation.await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_possible_answer_does_not_stop_a_working_claude_agent() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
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
    hook(
        &mut peer,
        terminal,
        "UserPromptSubmit",
        json!({
            "hook_event_name":"UserPromptSubmit", "session_id":launch.session,
            "prompt":"Continue the draft",
        }),
    )
    .await;
    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(pair.first.home.clone(), true);
    core.service()
        .read_limits_for_start(&pair.first.id)
        .unwrap();
    assert_eq!(notices(&core, &pair.first), 1);
    let account = core
        .service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .account(&pair.first.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        account.account.overage,
        crate::wire::accounts::AccountOverage::Possible
    );
    two_looks(&core).await;
    assert!(terminal_generation(&core, terminal, 1).is_some());
    assert_eq!(
        adapter(&core, terminal).unwrap()["binding"]["state"],
        "running"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpressed_plan_does_not_read_held_signed_out_or_personally_chargeable_accounts() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
    let (mut caller, args) = plan_start(&core, &mut owner, &pair, false).await;
    let signed_out = Account::register(
        &core,
        &mut owner,
        "signed-out",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let possible = Account::register(
        &core,
        &mut owner,
        "possible",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let good = Account::register(&core, &mut owner, "free", AccountClient::ClaudeCode, false).await;
    extra_usage_for(&vendor, &mut owner, &good, false).await;
    assert_eq!(
        core.db()
            .execute(
                "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
                 WHERE id = ?1",
                params![signed_out.id],
            )
            .unwrap(),
        1
    );
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":possible.id, "overage":"possible"}),
        )
        .await);
    crate::ipc::control::tests::account_plan::holds::write_hold(
        &store(&core),
        &pair.second.id,
        now() + HOUR_MS,
    );
    plan(
        &core,
        &pair.project,
        &[
            (&pair.second, None),
            (&signed_out, None),
            (&possible, None),
            (&good, None),
        ],
        &[],
        false,
    );
    let blocked = [&pair.second, &signed_out, &possible];
    let before = blocked.map(|account| vendor.asked_of(account));
    let answer = caller.mutation("agent.start", args, Uuid::now_v7()).await;
    for (account, before) in blocked.into_iter().zip(before) {
        assert_eq!(
            vendor.asked_of(account),
            before,
            "{:?}: {answer}",
            account.home
        );
    }
    assert_account(ok(&answer), &good);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_names_a_due_charge_read_only_if_it_alone_blocks_the_plan() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_extra_usage().await;
    let account = &pair.second;
    extra_usage_for(&vendor, &mut owner, account, true).await;
    under_lock(&core, || {
        let expired = now() - 6 * MINUTE;
        assert_eq!(
            core.db()
                .execute(
                    "UPDATE accounts SET extra_charge_evidence = json_set(
                         extra_charge_evidence, '$.program.at', ?1
                     ) WHERE id = ?2",
                    params![expired, account.id],
                )
                .unwrap(),
            1
        );
    });
    let before = vendor.asked_of(account);
    let mut window = directory_test_picker(&core).await;
    let args = json!({"project_id":pair.project,"target":"new_agent","client":"claude_code"});
    plan(&core, &pair.project, &[(account, None)], &[], false);
    let clear_share = window.req("account.plan.preview", args.clone()).await;
    let preview = ok(&clear_share);
    assert!(preview["next"].is_null(), "{preview}");
    assert_eq!(
        preview["charge_check"]["account_id"], account.id,
        "{preview}"
    );

    plan(&core, &pair.project, &[(account, Some(0))], &[], false);
    let full_share = window.req("account.plan.preview", args).await;
    let preview = ok(&full_share);
    assert!(preview["next"].is_null(), "{preview}");
    assert!(preview.get("charge_check").is_none(), "{preview}");
    assert_eq!(vendor.asked_of(account), before);
}
