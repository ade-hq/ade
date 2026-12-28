//! A Codex quota failure on a linked key is an account balance wait.

use super::*;

const BALANCE_WAIT: &str = "key_balance";
const BALANCE_FEATURE: &str = "key_balance_wait";

async fn quota_failure(scene: &Scene) {
    scene
        .closes(
            "task_complete",
            Value::Null,
            json!({"codex_error_info":"usage_limit_exceeded"}),
        )
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_quota_failure_waits_for_the_linked_key_account() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;

    let tab = scene.tab().await;
    assert_eq!(
        tab["waits"]["reason"], BALANCE_WAIT,
        "an exhausted linked key waits for a person to fix its balance"
    );
    assert_eq!(tab["key_balance_refusal"]["account_id"], scene.account.id);
    assert_eq!(tab["key_balance_refusal"]["kind"], "balance");
    assert!(tab["restore_limit"].is_null());
    assert!(tab["key_sign_in_refusal"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_codex_turn_keeps_the_linked_key_refusal_after_its_start_leaves_the_tail() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    for code in ["usage_limit_exceeded", "project_spend_limit_exceeded"] {
        let turn = Uuid::now_v7();
        let started = now();
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&scene.rollout)
            .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","timestamp":timestamp(started),
            "payload":{"type":"task_started","turn_id":turn}})
        )
        .unwrap();
        // Ordinary tool output pushes the start beyond the 256 KiB display tail.
        for _ in 0..3 {
            writeln!(
                file,
                "{}",
                json!({"type":"response_item","timestamp":timestamp(started),
                "payload":{"type":"function_call_output","output":"x".repeat(96 * 1024)}})
            )
            .unwrap();
        }
        wait("the closing record follows the start", || {
            (now() > started).then_some(())
        })
        .await;
        let ended = now();
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","timestamp":timestamp(ended),
            "payload":{"type":"task_complete","turn_id":turn,"last_agent_message":null,
                "error":{"codex_error_info":code}}})
        )
        .unwrap();
        wait("the long turn ended", || {
            (adapter(&scene.core, &scene.terminal)?["turn"]["end"]["at"] == ended).then_some(())
        })
        .await;
        let tab = scene.tab().await;
        assert_eq!(
            tab["waits"]["reason"], BALANCE_WAIT,
            "{code} belongs to the linked key"
        );
        assert_eq!(tab["key_balance_refusal"]["account_id"], scene.account.id);
        assert_eq!(
            adapter(&scene.core, &scene.terminal).unwrap()["binding"]["state"],
            "waiting_input"
        );
        let args = json!({"terminal_id":scene.terminal["id"],"id":tab["waits"]["id"]});
        ok(&scene.owner.req("agent.go_on", args).await);
        assert_ne!(scene.tab().await["waits"]["reason"], BALANCE_WAIT);
        assert_no_subscription_prompt(&scene);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_quota_failure_on_the_previous_key_never_sets_a_subscription_limit() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    // The account changed slots while the generation still held the previous entry.
    let handle = scene.core.service().store_handle().unwrap();
    let guard = handle.lock().unwrap();
    assert_eq!(scene.core.db().execute(
        "UPDATE accounts SET key_binding = json_set(key_binding, '$.slot', ?2) WHERE id = ?1",
        params![scene.account.id, Uuid::now_v7().to_string()],
    ).unwrap(), 1);
    drop(guard);
    quota_failure(&scene).await;
    let state = adapter(&scene.core, &scene.terminal).unwrap();
    assert!(
        state["key_balance_refusal"].is_null(),
        "the new key was never refused"
    );
    assert_eq!(
        state["binding"]["state"], "waiting_input",
        "a skipped refusal is not a subscription limit"
    );
    assert_ne!(scene.tab().await["waits"]["reason"], "limit");
}

fn assert_no_subscription_prompt(scene: &Scene) {
    let handle = scene.core.service().store_handle().unwrap();
    let state = handle
        .lock()
        .unwrap()
        .claude_generation(
            scene.terminal["id"].as_str().unwrap(),
            scene.terminal["generation"].as_u64().unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        crate::agents::codex_binding::limit_prompt_at(&state, None, now()),
        Err("not_at_limit"),
        "a linked key's last completion cannot authorize a subscription limit move"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuing_a_codex_key_wait_does_not_expose_a_subscription_limit_prompt() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;
    let id = scene.tab().await["waits"]["id"].clone();
    ok(&scene
        .owner
        .req(
            "agent.go_on",
            json!({"terminal_id":scene.terminal["id"],"id":id}),
        )
        .await);
    assert_ne!(scene.tab().await["waits"]["reason"], BALANCE_WAIT);
    assert_no_subscription_prompt(&scene);
}

async fn codex_spend_limit_waits_on_the_linked_account(code: &str, scope: &str) {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    // Both pins retain these scope-specific codes in CodexErrorInfo.
    // protocol/src/error.rs:631–639 on 0.178.0 and :603–611 on 0.180.0.
    scene
        .closes(
            "task_complete",
            Value::Null,
            json!({"codex_error_info": code}),
        )
        .await;
    let tab = scene.tab().await;
    assert_eq!(
        tab["waits"]["reason"], BALANCE_WAIT,
        "a linked Codex spend-limit refusal waits for a person"
    );
    assert_eq!(tab["key_balance_refusal"]["account_id"], scene.account.id);
    assert_eq!(tab["key_balance_refusal"]["kind"], "spend_limit");
    assert_eq!(tab["key_balance_refusal"]["scope"], scope);
    assert!(tab["restore_limit"].is_null());
    assert!(tab["key_sign_in_refusal"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_api_key_spend_limit_waits_for_the_linked_key_account() {
    codex_spend_limit_waits_on_the_linked_account("api_key_spend_limit_exceeded", "key").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_project_spend_limit_waits_for_the_linked_key_account() {
    codex_spend_limit_waits_on_the_linked_account("project_spend_limit_exceeded", "project").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_organization_spend_limit_waits_for_the_linked_key_account() {
    codex_spend_limit_waits_on_the_linked_account(
        "organization_spend_limit_exceeded",
        "organization",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_subscription_quota_failure_stays_at_its_subscription_limit() {
    let mut scene = Scene::for_payer(false, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;

    let state = adapter(&scene.core, &scene.terminal).unwrap();
    assert_eq!(state["binding"]["state"], "at_limit");
    let tab = scene.tab().await;
    assert_ne!(tab["waits"]["reason"], BALANCE_WAIT);
    assert!(tab["key_balance_refusal"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_codex_rate_limit_on_a_linked_key_does_not_become_a_balance_wait() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    // In rust-v0.178.0 and rust-v0.180.0, codex-api/src/api_bridge.rs:158–165
    // and :164–171 map 503 slow_down to RateLimitExceeded. Protocol/src/error.rs:640
    // and :612 carry it through, with the wire's snake_case in codex_error_info.rs:13–27.
    // Plain HTTP 429 takes RetryLimit in api_bridge.rs:300–310 and :306–316,
    // mapped to ResponseTooManyFailedAttempts in protocol/src/error.rs:661 and :633.
    for (info, code) in [
        (json!("rate_limit_exceeded"), "rate_limit_exceeded"),
        (
            json!({"response_too_many_failed_attempts": {"http_status_code":429}}),
            "response_too_many_failed_attempts",
        ),
    ] {
        scene
            .closes(
                "task_complete",
                Value::Null,
                json!({"codex_error_info":info}),
            )
            .await;
        let state = adapter(&scene.core, &scene.terminal).unwrap();
        assert_eq!(state["turn"]["end"]["outcome"], "failed");
        assert_eq!(state["turn"]["end"]["code"], code);
        assert_eq!(state["binding"]["state"], "waiting_input");
        let tab = scene.tab().await;
        assert_ne!(tab["waits"]["reason"], BALANCE_WAIT);
        assert!(tab["key_balance_refusal"].is_null());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_balance_wait_keeps_letters_in_the_queue() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    let (mut worker, _) = scene.core.capability(&scene.launch).await;
    quota_failure(&scene).await;

    let sent = scene
        .owner
        .mutation(
            "mail.send",
            json!({
                "project_id":scene.project,
                "to":{"kind":"role","role_id":scene.role},
                "text":"Review this change"
            }),
            Uuid::now_v7(),
        )
        .await;
    let delivered = &ok(&sent)["message"]["delivery"];
    assert_eq!(delivered["state"], "queued");
    assert_eq!(
        delivered["kept"], BALANCE_WAIT,
        "the sender can see why the letter is waiting"
    );
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]));
    assert_eq!(scene.tab().await["unread_mail_count"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_linked_key_balance_wait_has_no_automatic_reset() {
    // The fake Git reports the team checkout when the core validates it on restart.
    let mut scene = Scene::in_project("team", true, &[BALANCE_FEATURE]).await;
    reboot_policy(&mut scene.owner, &json!({"role":{"id":scene.role}})).await;
    quota_failure(&scene).await;
    let before = scene.tab().await;
    assert_eq!(
        before["waits"]["reason"], BALANCE_WAIT,
        "a balance wait sets no subscription reset"
    );

    let id = scene.terminal["id"].as_str().unwrap();
    let generation = scene.terminal["generation"].as_u64().unwrap();
    assert!(
        scene
            .core
            .service()
            .pty
            .asked(id, generation)
            .reset
            .is_none()
    );
    drop(scene.owner);
    scene.core.restart();
    drop(scene.core.owner().await);

    wait("recovery held by the exhausted linked account", || {
        let handle = scene.core.service().store_handle().unwrap();
        let store = handle.lock().unwrap();
        let episode = store.open_episode(&scene.role).ok()??;
        (episode.wait_reason.as_deref() == Some(BALANCE_WAIT) && episode.attempts == 0)
            .then_some(())
    })
    .await;
    assert_no_launch(&scene.core);
    let features = [FEATURES, &[BALANCE_FEATURE]].concat();
    let mut owner = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await
        .0;
    let list = owner.req("terminal.list", json!({})).await;
    let tab = ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == id)
        .unwrap();
    assert_eq!(tab["generation"], generation);
    assert_eq!(tab["key_balance_refusal"]["account_id"], scene.account.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_codex_agents_on_one_exhausted_key_send_one_account_notice() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    drop(core.owner().await);
    let features = [FEATURES, &[BALANCE_FEATURE]].concat();
    let mut owner = core.hello(core.owner_pid, None, &features).await.0;
    let project = core.project("codex-balance-notice");
    let account = Account::create_codex(&mut owner, "Linked Codex").await;
    account.catalogue(&["gpt-6.2-sol"]);

    let mut roles = Vec::new();
    for role in ["worker", "reviewer"] {
        let started = start_codex(&mut owner, &project, &account, role).await;
        let terminal = started["terminal"].clone();
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &terminal, &launch, false).await;
        roles.push((terminal, launch));
    }
    key_without_limit::mark_key_without_limit(&core, &account);
    let notices = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.stage == Stage::Core("notifications.owner_key_balance"))
            .count()
    };
    for (terminal, launch) in &roles {
        mark_linked_launch(&core, terminal);
        mark_handoff(&core, &account, terminal);
        let path = account.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        ));
        close_turn(
            &core,
            terminal,
            &path,
            "task_complete",
            Value::Null,
            json!({"codex_error_info":"usage_limit_exceeded"}),
        )
        .await;
        let list = owner.req("terminal.list", json!({})).await;
        let tab = ok(&list)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == terminal["id"])
            .unwrap();
        assert_eq!(tab["waits"]["reason"], BALANCE_WAIT);
        assert_eq!(tab["key_balance_refusal"]["account_id"], account.id);
    }
    wait("one notice for the exhausted linked account", || {
        (notices() > 0).then_some(())
    })
    .await;
    let service = core.service();
    let initial = service.pty.limit_looks();
    wait("two standing-account looks completed", || {
        (service.pty.limit_looks() >= initial + 2).then_some(())
    })
    .await;
    assert_eq!(notices(), 1, "both agents use the same linked account");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuing_without_a_good_turn_does_not_send_again_for_the_same_key() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;
    wait("the first balance notice", || {
        (balance_notices(&scene.core) == 1).then_some(())
    })
    .await;
    let renamed = scene
        .owner
        .req(
            "account.update",
            json!({"account_id":scene.account.id,"label":"Renamed linked key"}),
        )
        .await;
    assert_eq!(ok(&renamed)["account"]["label"], "Renamed linked key");
    for _ in 0..2 {
        let id = scene.tab().await["waits"]["id"].clone();
        ok(&scene
            .owner
            .req(
                "agent.go_on",
                json!({"terminal_id":scene.terminal["id"],"id":id}),
            )
            .await);
        quota_failure(&scene).await;
        let tab = scene.tab().await;
        assert_eq!(tab["waits"]["reason"], BALANCE_WAIT);
        let handle = scene.core.service().store_handle().unwrap();
        assert!(
            crate::pty::key_balance::claim_notice(
                &handle.lock().unwrap(),
                scene.terminal["id"].as_str().unwrap(),
                scene.terminal["generation"].as_u64().unwrap(),
                tab["waits"]["id"].as_str().unwrap(),
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(balance_notices(&scene.core), 1);
    }
    drop(scene.owner);
    scene.core.restart();
    drop(scene.core.owner().await);
    let notified: bool = scene
        .core
        .db()
        .query_row(
            "SELECT json_extract(key_binding, '$.balance_notified') FROM accounts WHERE id = ?1",
            [&scene.account.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(notified, "the same key stays notified after a restart");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_balance_wait_requires_the_feature_in_lists_and_events() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;
    let tab = scene.tab().await;
    assert_eq!(tab["waits"]["reason"], BALANCE_WAIT);
    assert!(tab["key_balance_refusal"].is_object());

    let mut old = scene
        .core
        .hello(scene.core.owner_pid, None, FEATURES)
        .await
        .0;
    let list = old.req("terminal.list", json!({})).await;
    let listed = ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == tab["id"])
        .unwrap();
    assert_ne!(listed["waits"]["reason"], BALANCE_WAIT);
    assert!(listed["key_balance_refusal"].is_null());

    ok(&old
        .req("events.subscribe", json!({"topics":["terminals"]}))
        .await);
    ok(&scene
        .owner
        .req(
            "terminal.rename",
            json!({
                "terminal_id":tab["id"],
                "title":"Balance blocked"
            }),
        )
        .await);
    let update = tokio::time::timeout(BOUND, async {
        loop {
            let event = old.read().await;
            let updated = &event["data"]["terminal"];
            if event["name"] == "terminal.updated"
                && updated["id"] == tab["id"]
                && updated["title"] == "Balance blocked"
            {
                return updated.clone();
            }
        }
    })
    .await
    .expect("the older window receives the renamed terminal");
    assert_ne!(update["waits"]["reason"], BALANCE_WAIT);
    assert!(update["key_balance_refusal"].is_null());
}

fn balance_notices(core: &Core) -> usize {
    core.trace
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.stage == Stage::Core("notifications.owner_key_balance"))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_good_turn_on_the_same_key_by_another_agent_rearms_one_balance_notice() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    drop(core.owner().await);
    let features = [FEATURES, &[BALANCE_FEATURE]].concat();
    let mut owner = core.hello(core.owner_pid, None, &features).await.0;
    let project = core.project("balance-notice-reset");
    let account = Account::create_codex(&mut owner, "Linked Codex").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let mut roles = Vec::new();
    for role in ["worker", "reviewer"] {
        let started = start_codex(&mut owner, &project, &account, role).await;
        let terminal = started["terminal"].clone();
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &terminal, &launch, false).await;
        let path = account.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        ));
        roles.push((terminal, path));
    }
    key_without_limit::mark_key_without_limit(&core, &account);
    for (terminal, _) in &roles {
        mark_linked_launch(&core, terminal);
        mark_handoff(&core, &account, terminal);
    }
    let [(worker, worker_path), (reviewer, reviewer_path)] = roles.as_slice() else {
        panic!("the two agents must be enrolled");
    };
    let exhausted = || json!({"codex_error_info":"usage_limit_exceeded"});
    // This turn was already running when the other agent hit the balance refusal.
    let reviewer_bound = adapter(&core, reviewer).unwrap()["binding"]["session"]["bound_at"]
        .as_str()
        .and_then(parse_limit_timestamp)
        .unwrap();
    wait(
        "the early turn belongs to the reviewer's current binding",
        || (now() > reviewer_bound).then_some(()),
    )
    .await;
    let early = Uuid::now_v7();
    let early_at = now();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(reviewer_path)
        .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"event_msg","timestamp":timestamp(early_at),
        "payload":{"type":"task_started","turn_id":early}})
    )
    .unwrap();
    wait("the refusal follows the first start", || {
        (now() > early_at).then_some(())
    })
    .await;
    close_turn(
        &core,
        worker,
        worker_path,
        "task_complete",
        Value::Null,
        exhausted(),
    )
    .await;
    wait("the first balance notice", || {
        (balance_notices(&core) == 1).then_some(())
    })
    .await;
    let ended = now();
    writeln!(file, "{}", json!({"type":"event_msg","timestamp":timestamp(ended),
        "payload":{"type":"task_complete","turn_id":early,"last_agent_message":"Done","error":null}})).unwrap();
    wait("the early turn has completed", || {
        (adapter(&core, reviewer)?["turn"]["end"]["at"] == ended).then_some(())
    })
    .await;
    close_turn(
        &core,
        worker,
        worker_path,
        "task_complete",
        Value::Null,
        exhausted(),
    )
    .await;
    let handle = core.service().store_handle().unwrap();
    let first_at = adapter(&core, worker).unwrap()["key_balance_refusal"]["at"]
        .as_i64()
        .unwrap();
    let generation = worker["generation"].as_u64().unwrap();
    assert!(
        crate::pty::key_balance::claim_notice(
            &handle.lock().unwrap(),
            worker["id"].as_str().unwrap(),
            generation,
            &format!("key_balance:{generation}:{first_at}"),
        )
        .unwrap()
        .is_none(),
        "a turn begun before the refusal cannot rearm the notice"
    );
    assert_eq!(balance_notices(&core), 1);

    wait("the successful turn starts after the last refusal", || {
        (now() > first_at).then_some(())
    })
    .await;
    close_turn(
        &core,
        reviewer,
        reviewer_path,
        "task_complete",
        json!("Done"),
        Value::Null,
    )
    .await;
    close_turn(
        &core,
        worker,
        worker_path,
        "task_complete",
        Value::Null,
        exhausted(),
    )
    .await;
    wait(
        "the next refusal sends exactly one new balance notice",
        || (balance_notices(&core) >= 2).then_some(()),
    )
    .await;
    close_turn(
        &core,
        reviewer,
        reviewer_path,
        "task_complete",
        Value::Null,
        exhausted(),
    )
    .await;
    let second_at = adapter(&core, reviewer).unwrap()["key_balance_refusal"]["at"]
        .as_i64()
        .unwrap();
    let generation = reviewer["generation"].as_u64().unwrap();
    assert!(
        crate::pty::key_balance::claim_notice(
            &handle.lock().unwrap(),
            reviewer["id"].as_str().unwrap(),
            generation,
            &format!("key_balance:{generation}:{second_at}"),
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(balance_notices(&core), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_turn_clears_the_balance_wait_without_continue() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;
    let at = adapter(&scene.core, &scene.terminal).unwrap()["key_balance_refusal"]["at"]
        .as_i64()
        .unwrap();
    wait("the good turn starts later than the refusal", || {
        (now() > at).then_some(())
    })
    .await;
    scene
        .closes("task_complete", json!("Done"), Value::Null)
        .await;
    let tab = scene.tab().await;
    assert!(
        tab["key_balance_refusal"].is_null(),
        "a good turn lifts its own hold"
    );
    assert_ne!(tab["waits"]["reason"], BALANCE_WAIT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_successful_codex_turn_rearms_the_balance_notice() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    quota_failure(&scene).await;
    wait("the first balance notice", || {
        (balance_notices(&scene.core) == 1).then_some(())
    })
    .await;
    let tab = scene.tab().await;
    let args = json!({"terminal_id":scene.terminal["id"],"id":tab["waits"]["id"]});
    ok(&scene.owner.req("agent.go_on", args).await);
    let refused = adapter(&scene.core, &scene.terminal).unwrap()["key_balance_refusal"]["at"]
        .as_i64()
        .unwrap();
    wait("the long turn starts after the refusal", || {
        (now() > refused).then_some(())
    })
    .await;
    let started = now();
    let turn = Uuid::now_v7();
    let mut rollout = fs::OpenOptions::new()
        .append(true)
        .open(&scene.rollout)
        .unwrap();
    writeln!(
        rollout,
        "{}",
        json!({
            "type":"event_msg","timestamp":timestamp(started),
            "payload":{"type":"task_started","turn_id":turn}
        })
    )
    .unwrap();
    for _ in 0..3 {
        writeln!(
            rollout,
            "{}",
            json!({
                "type":"response_item","timestamp":timestamp(started),
                "payload":{"type":"function_call_output","output":"x".repeat(96 * 1024)}
            })
        )
        .unwrap();
    }
    wait("the long turn ends after it starts", || {
        (now() > started).then_some(())
    })
    .await;
    let ended = now();
    writeln!(rollout, "{}", json!({
        "type":"event_msg","timestamp":timestamp(ended),
        "payload":{"type":"task_complete","turn_id":turn,"last_agent_message":"Done","error":null}
    })).unwrap();
    wait("the successful completion is read", || {
        (adapter(&scene.core, &scene.terminal)?["turn"]["end"]["at"] == ended).then_some(())
    })
    .await;
    quota_failure(&scene).await;
    wait(
        "the next refusal posts a new notice after the long turn",
        || (balance_notices(&scene.core) >= 2).then_some(()),
    )
    .await;
    assert_eq!(balance_notices(&scene.core), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_balance_refusal_moves_only_to_a_proven_subscription_when_enabled() {
    use crate::accounts::moves::{BillingCheck, TargetRequest, no_plan_pays};
    use crate::wire::common::ErrorCode;

    for (auto_move, target_key, target_reports_key, extra_charges) in [
        (true, false, false, "none"),
        (false, false, false, "none"),
        (true, true, false, "none"),
        (true, false, true, "none"),
        (true, false, false, "possible"),
        (true, false, false, "unknown"),
    ] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 50\nreading_min_interval_ms = 1\n",
            None,
        );
        let launches = fake_codex(&core);
        drop(core.owner().await);
        let features = [FEATURES, &[BALANCE_FEATURE]].concat();
        let mut owner = core.hello(core.owner_pid, None, &features).await.0;
        let project = core.project("codex-balance-move");
        let source = Account::create_codex(&mut owner, "Exhausted Codex key").await;
        let target = Account::create_codex(&mut owner, "Fallback Codex").await;
        for account in [&source, &target] {
            account.catalogue(&["gpt-6.2-sol"]);
            account.reading(&core, 20, now() + 60 * 60 * 1000);
        }
        crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &target);
        let started = start_codex(&mut owner, &project, &source, "worker").await;
        let terminal = &started["terminal"];
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&source, &launch);
        prove_codex(&core, terminal, &launch, false).await;
        mark_linked(&core, &source, terminal);
        mark_handoff(&core, &source, terminal);

        if target_key {
            key_without_limit::mark_key_without_limit(&core, &target);
        }
        if target_reports_key {
            fs::write(target.home.join(SIGNED_IN_WITH), "apiKey").unwrap();
        }
        if extra_charges != "none" {
            let updated = owner
                .req(
                    "account.update",
                    json!({"account_id":target.id, "overage":extra_charges}),
                )
                .await;
            assert_eq!(ok(&updated)["account"]["overage"], extra_charges);
        }
        plan(
            &core,
            &project,
            &[(&source, None), (&target, None)],
            &[],
            auto_move,
        );
        let path = source.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        ));
        let moves = auto_move && !target_key && !target_reports_key && extra_charges == "none";
        let choice = (auto_move && !moves).then(|| {
            core.service()
                .pty
                .park_left_out_of(terminal["id"].as_str().unwrap())
        });
        close_turn(
            &core,
            terminal,
            &path,
            "task_complete",
            Value::Null,
            json!({"codex_error_info":"usage_limit_exceeded"}),
        )
        .await;

        if moves {
            let moved = wait("the exhausted key moved to the proven subscription", || {
                terminal_generation(&core, terminal, 2)
            })
            .await;
            let list = owner.req("terminal.list", json!({})).await;
            let current = ok(&list)["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tab| tab["id"] == moved["id"])
                .unwrap();
            assert!(
                current["accounts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|binding| binding["account_id"] == target.id)
            );
            assert!(current["key_balance_refusal"].is_null());
        } else {
            let service = core.service();
            if let Some(choice) = choice {
                let held = choice.clone();
                let parked = tokio::task::spawn_blocking(move || held.parks_within(BOUND)).await;
                choice.open();
                assert!(
                    parked.unwrap(),
                    "the automatic choice must leave the target out"
                );
            }
            let initial = service.pty.limit_looks();
            wait("two standing-account looks completed", || {
                (service.pty.limit_looks() >= initial + 2).then_some(())
            })
            .await;
            let list = owner.req("terminal.list", json!({})).await;
            let current = ok(&list)["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tab| tab["id"] == terminal["id"])
                .unwrap();
            assert_eq!(current["waits"]["reason"], BALANCE_WAIT);
            assert_eq!(current["generation"], terminal["generation"]);
            assert!(current["account_move_blocked"].is_null());
            assert!(launches.try_recv().is_err());
            let shared = service.store_handle().unwrap();
            let (stored, cwd) = {
                let store = shared.lock().unwrap();
                let row = store
                    .terminal(terminal["id"].as_str().unwrap())
                    .unwrap()
                    .unwrap();
                (
                    store.account(&target.id).unwrap().unwrap(),
                    row.cwd_canonical,
                )
            };
            assert_eq!(stored.account.key.is_some(), target_key);
            if !target_key {
                assert_eq!(json!(stored.account.overage), extra_charges);
            }
            if auto_move {
                // A balance wait writes no move block. Read the admission reason for the same
                // target from the move gate itself, which also checks the target's hook trust.
                let env = ade_platform::Environment::new();
                let refused = service
                    .admit_managed_move_target(&TargetRequest {
                        role_key: started["role"]["id"].as_str().unwrap(),
                        source: &source.id,
                        target: &target.id,
                        client: AccountClient::Codex,
                        cwd: cwd.as_path(),
                        project: Some(&project),
                        confirm_spend: false,
                        billing: Some(BillingCheck {
                            env: &env,
                            codex_openai_thread: true,
                        }),
                        permission: Default::default(),
                        by_hand: false,
                        by_agent: false,
                    })
                    .expect_err("the checked target must still be ineligible");
                if target_key {
                    assert_eq!(refused.code, ErrorCode::AccountUnusable, "{refused:?}");
                    assert_eq!(refused.details["reason"], "key_spending_off");
                } else {
                    assert_eq!(refused.code, ErrorCode::MeteredTarget, "{refused:?}");
                    assert_eq!(no_plan_pays(&refused), target_reports_key, "{refused:?}");
                }
            }
        }
    }
}

async fn balance_letter(scene: &mut Scene, text: &str) -> Value {
    let sent = scene
        .owner
        .mutation(
            "mail.send",
            json!({
                "project_id":scene.project,
                "to":{"kind":"role","role_id":scene.role},
                "text":text
            }),
            Uuid::now_v7(),
        )
        .await;
    ok(&sent)["message"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_continuing_a_codex_balance_wait_releases_one_letter_until_a_new_refusal() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    let (mut worker, _) = scene.core.capability(&scene.launch).await;
    quota_failure(&scene).await;
    let first = scene.tab().await["waits"].clone();
    assert_eq!(
        first["reason"], BALANCE_WAIT,
        "the exhausted key holds the letter for the person's continuation"
    );
    let letter = balance_letter(&mut scene, "Review this change").await;
    assert_eq!(letter["delivery"]["kept"], BALANCE_WAIT);
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]));

    let features = [FEATURES, &[BALANCE_FEATURE]].concat();
    let (window, welcome) = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await;
    let features = welcome["features"].as_array().unwrap();
    assert!(features.contains(&json!(BALANCE_FEATURE)));
    assert!(!features.contains(&json!("letters_held")));
    scene.owner = window;
    assert_eq!(scene.tab().await["waits"]["id"], first["id"]);

    let args = json!({"terminal_id":scene.terminal["id"], "id":first["id"]});
    assert_eq!(
        ok(&scene.owner.req("agent.go_on", args.clone()).await),
        &json!({})
    );
    assert_ne!(scene.tab().await["waits"]["reason"], BALANCE_WAIT);
    let inbox = worker.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["id"], letter["id"]);
    ok(&worker
        .req("mail.ack", json!({"message_ids":[letter["id"]]}))
        .await);
    ok(&scene.owner.req("agent.go_on", args).await);
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]));

    quota_failure(&scene).await;
    let second = scene.tab().await["waits"].clone();
    assert_eq!(second["reason"], BALANCE_WAIT);
    assert_ne!(first["id"], second["id"]);
    let letter = balance_letter(&mut scene, "Review the follow-up").await;
    assert_eq!(letter["delivery"]["kept"], BALANCE_WAIT);
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_event_wait_keeps_the_letter_until_the_person_continues() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    let (mut listener, _) = scene.core.capability(&scene.launch).await;
    listener
        .send(&json!({"t":"req", "id":1, "op":"event.wait",
            "args":{"for":[{"kind":"mail"}], "wait_ms":20_000}}))
        .await;
    let service = scene.core.service();
    let terminal = scene.terminal["id"].as_str().unwrap().to_owned();
    let generation = scene.terminal["generation"].as_u64().unwrap();
    let listening = || {
        service
            .mail
            .waits
            .takes_mail_now(&scene.role, &terminal, generation)
    };
    wait("the event wait is listening for mail", || {
        listening().then_some(())
    })
    .await;

    quota_failure(&scene).await;
    let reason = scene.tab().await["waits"].clone();
    assert_eq!(reason["reason"], BALANCE_WAIT);
    let letter = balance_letter(&mut scene, "Review the waiting dispatch").await;
    assert_eq!(letter["delivery"]["kept"], BALANCE_WAIT);
    assert!(
        !service.mail.waits.calls(&terminal, generation).is_empty(),
        "the event remains open while the key is exhausted"
    );
    let (mut inbox, _) = scene.core.capability(&scene.launch).await;
    assert_eq!(
        ok(&inbox.req("mail.inbox", json!({})).await)["messages"],
        json!([])
    );
    ok(&scene
        .owner
        .req(
            "agent.go_on",
            json!({"terminal_id":terminal, "id":reason["id"]}),
        )
        .await);

    let answer = listener.read().await;
    let result = ok(&answer);
    assert_eq!(result["state"], "met");
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["id"], letter["id"]);
    let ack = inbox
        .req("mail.ack", json!({"message_ids":[letter["id"]]}))
        .await;
    assert_eq!(ok(&ack)["messages"][0]["delivery"]["state"], "acked");
    assert_eq!(
        ok(&inbox.req("mail.inbox", json!({})).await)["messages"],
        json!([])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_codex_key_clears_the_wait_for_the_previous_keys_balance() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    let mut vendor = Vendor::start(&scene.core).await;
    quota_failure(&scene).await;
    assert_eq!(scene.tab().await["waits"]["reason"], BALANCE_WAIT);

    let replace = scene.owner.mutation(
        "account.key_replace",
        json!({"account_id":scene.account.id, "key":format!("stand-in-{}", Uuid::now_v7())}),
        Uuid::now_v7(),
    );
    let (result, ()) = tokio::join!(replace, async {
        vendor.next().await.send(Some(200)).unwrap();
    });
    assert_eq!(ok(&result)["account"]["key"]["state"], "stored");
    let tab = scene.tab().await;
    assert_ne!(tab["waits"]["reason"], BALANCE_WAIT);
    assert!(tab["key_balance_refusal"].is_null());
    assert_eq!(tab["generation"], scene.terminal["generation"]);
    assert_no_subscription_prompt(&scene);
    vendor.quiet().await;
    assert_eq!(
        vendor.count(),
        1,
        "only the requested replacement checks the key"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_balance_wait_sends_no_vendor_request_across_looks_and_restart() {
    let mut scene = Scene::for_payer(true, &[BALANCE_FEATURE]).await;
    let mut vendor = Vendor::start(&scene.core).await;
    reboot_policy(&mut scene.owner, &json!({"role":{"id":scene.role}})).await;
    quota_failure(&scene).await;
    let before = scene.tab().await["waits"]["reason"].clone();
    {
        let service = scene.core.service();
        let initial = service.pty.limit_looks();
        wait("two standing-account looks completed", || {
            (service.pty.limit_looks() >= initial + 2).then_some(())
        })
        .await;
    }
    vendor.quiet().await;
    assert_eq!(vendor.count(), 0);

    drop(scene.owner);
    scene.core.restart();
    vendor.attach(&scene.core);
    drop(scene.core.owner().await);
    {
        let service = scene.core.service();
        let initial = service.pty.limit_looks();
        wait("two standing-account looks completed after restart", || {
            (service.pty.limit_looks() >= initial + 2).then_some(())
        })
        .await;
    }
    vendor.quiet().await;
    assert_eq!(
        vendor.count(),
        0,
        "a balance wait never checks the vendor by itself"
    );
    assert_eq!(
        before, BALANCE_WAIT,
        "the zero requests were observed during a balance hold"
    );
}
