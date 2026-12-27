use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::notices;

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
    extra_usage_for(&vendor, &mut owner, &pair.second, true).await;
    release.send(()).unwrap();
    gate.await.unwrap();
    let refused = start.await.unwrap();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&core);
    assert_eq!(notices(&core, &pair.second), 1);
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
