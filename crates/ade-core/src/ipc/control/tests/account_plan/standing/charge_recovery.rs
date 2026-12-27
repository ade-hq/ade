use super::*;

const WAIT: &str = "extra_charges_unanswered";

fn look(core: &Core) {
    crate::supervisor::duty::tick(&core.service());
}

async fn recover_after_reboot(owner: &mut Client, started: &Value) {
    ok(&owner.req("role.recovery.set", json!({
        "role_id":started["role"]["id"], "on_reboot":true, "on_reset":false, "on_crash":false,
        "authority":"ade", "expect_revision":0
    })).await);
}

fn next_look(core: &Core, account: &Account) -> (i64, i64) {
    core.db()
        .query_row(
            "SELECT json_extract(extra_charge_evidence, '$.recovery_wait.asked_at'),
                json_extract(extra_charge_evidence, '$.recovery_wait.next_at')
         FROM accounts WHERE id = ?1",
            [&account.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn move_due_look_into_the_past(core: &Core, account: &Account, ago: i64) {
    let db = core.db();
    let then = now() - ago;
    db.execute(
        "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
            '$.recovery_wait.next_at', ?2) WHERE id = ?1",
        params![account.id, then],
    )
    .unwrap();
    db.execute(
        "UPDATE recovery_episodes SET due_at = ?2 WHERE account_id = ?1 AND wait_reason = ?3",
        params![account.id, then, WAIT],
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_charge_read_retries_once_for_two_recoveries_after_a_restart() {
    if !has_a_probe() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (mut core, vendor, mut owner, pair) = with_pair(core).await;
    vendor.updated.store(true, Ordering::SeqCst);
    vendor.says(30, now() + 60 * MINUTE);
    let account = &pair.first;
    let mut agents = Vec::new();
    for key in ["first", "second"] {
        let (started, launch) = core
            .launch(&mut owner, &pair.project, &account.id, key, "worker")
            .await;
        let terminal = &started["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        recover_after_reboot(&mut owner, &started).await;
        agents.push((started, peer));
    }
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":"unknown"}),
        )
        .await);
    let before = vendor.asked_of(account);
    core.restart();
    look(&core);

    for (started, _) in &agents {
        let id = started["role"]["id"].as_str().unwrap();
        let record = store(&core)
            .lock()
            .unwrap()
            .open_episode(id)
            .unwrap()
            .expect("silence keeps the recovery open");
        assert_eq!(record.wait_reason.as_deref(), Some(WAIT));
        assert_eq!(record.attempts, 0);
        assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
    }
    assert_eq!(
        vendor.asked_of(account),
        before + 1,
        "one initial question for both roles"
    );
    let first = next_look(&core, account);
    assert_eq!(first.1 - first.0, MINUTE);

    core.restart();
    look(&core);
    assert_eq!(next_look(&core, account), first, "restart kept the cadence");
    assert_eq!(vendor.asked_of(account), before + 1);

    move_due_look_into_the_past(&core, account, 30 * MINUTE);
    look(&core);
    let second = next_look(&core, account);
    assert_eq!(
        vendor.asked_of(account),
        before + 2,
        "one question after a long sleep"
    );
    assert_eq!(second.1 - second.0, 5 * MINUTE);
    look(&core);
    assert_eq!(vendor.asked_of(account), before + 2);

    let old = now() - 30 * MINUTE;
    let delivery = "notifications.recovery_waiting_for_charges";
    let notices = traced(&core, delivery);
    core.db()
        .execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
            '$.recovery_wait.started_at', ?2) WHERE id = ?1",
            params![account.id, old],
        )
        .unwrap();
    look(&core);
    look(&core);
    assert_eq!(
        traced(&core, delivery),
        notices + 1,
        "one notice for both roles"
    );
    core.restart();
    look(&core);
    assert_eq!(
        traced(&core, delivery),
        notices + 1,
        "the notice stays recorded across restart"
    );

    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), false);
    move_due_look_into_the_past(&core, account, 1);
    look(&core);
    look(&core);
    for (started, _) in &agents {
        wait("the agent came back on a clean answer", || {
            terminal_generation(&core, &started["terminal"], 2)
        })
        .await;
        assert!(terminal_generation(&core, &started["terminal"], 3).is_none());
    }
    assert_eq!(
        vendor.asked_of(account),
        before + 3,
        "the clean answer also serves both roles"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_reply_without_credits_waits_and_confirmed_credits_end_the_wait() {
    use crate::ipc::control::tests::account_plan::extra_usage::codex_probe;

    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        None,
    );
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method == "account/rateLimits/read" {
            seen.fetch_add(1, Ordering::SeqCst);
        }
    });
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "only").await;
    account.catalogue(&["gpt-6.2-sol"]);
    crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &account);
    account.reading(&core, 20, now() + 60 * MINUTE);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launched = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launched);
    prove_codex(&core, terminal, &launched, false).await;
    codex_notify(&mut owner, terminal, &launched.session).await;
    recover_after_reboot(&mut owner, &started).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":"unknown"}),
        )
        .await);
    let before = requests.load(Ordering::SeqCst);
    core.restart();
    look(&core);

    let role = started["role"]["id"].as_str().unwrap();
    let waiting = store(&core)
        .lock()
        .unwrap()
        .open_episode(role)
        .unwrap()
        .expect("a missing credits block keeps recovery open");
    assert_eq!(waiting.wait_reason.as_deref(), Some(WAIT));
    assert_eq!(requests.load(Ordering::SeqCst), before + 1);
    let paid = codex_probe(
        &core,
        json!({"hasCredits":true, "balance":"14", "unlimited":false}),
    );
    move_due_look_into_the_past(&core, &account, 1);
    look(&core);
    let last = store(&core)
        .lock()
        .unwrap()
        .episode_of(role, 1)
        .unwrap()
        .unwrap();
    assert_eq!(last.state, crate::store::EpisodeState::Failed);
    assert_eq!(last.reason.as_deref(), Some("metered"));
    assert_eq!(paid.load(Ordering::SeqCst), 1);
    assert!(terminal_generation(&core, terminal, 2).is_none());
}
