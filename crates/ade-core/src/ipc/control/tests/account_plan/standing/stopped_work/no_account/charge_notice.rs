use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::codex_probe;

async fn shows_automatic_recovery(core: &Core, project: &str, terminal: &Value) {
    let mut window = window_with_limit_answer(core).await;
    let tab = stopped_limit_tab(&mut window, project, terminal).await;
    assert_eq!(tab["limit_goes_on"], true, "{tab}");
}

async fn listed_account(owner: &mut Client, account: &Account) -> Value {
    let list = owner.req("account.list", json!({})).await;
    ok(&list)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["id"] == account.id)
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_credit_read_changes_the_stopped_tabs_answer() {
    let core = Core::start_fixture(FakeContainment::Cgroup, RECOVERY, None);
    let launches = fake_codex(&core);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "only").await;
    account.catalogue(&["gpt-6.2-sol"]);
    crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &account);
    account.reading(&core, 20, now() + HOUR);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    codex_notify(&mut owner, terminal, &launch.session).await;
    set_reset_recovery(&core, &mut owner, &started["role"]["id"], true).await;
    let reset = now() + 3 * HOUR;
    account.reading(&core, 100, reset);
    check_gates(&core, &project);
    stopped(&core, terminal).await;
    waits_for(&core, "limit").await;
    shows_automatic_recovery(&core, &project, terminal).await;

    // The read is due, but its saved window still says to wait for the future reset.
    under_lock(&core, || {
        account.reading_at(&core, 100, reset, now() - 2 * MINUTE)
    });
    let requests = codex_probe(
        &core,
        json!({"hasCredits":true, "balance":"14", "unlimited":false}),
    );
    let mut events = limit_tab_events(&core).await;
    assert_eq!(
        listed_account(&mut owner, &account).await["overage"],
        "none"
    );
    let reading = owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await;
    ok(&reading);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        listed_account(&mut owner, &account).await["overage"],
        "possible"
    );
    assert_eq!(
        limit_answers_for(&mut events, terminal).await,
        vec![json!(false)],
        "the Codex credit read must tell the stopped tab once"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_usage_read_changes_the_stopped_tabs_answer_even_when_its_numbers_are_superseded()
{
    if !require_probe() {
        return;
    }
    for superseded in [false, true] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            RECOVERY,
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let (core, vendor, mut owner, pair) = with_pair(core).await;
        vendor.updated.store(true, Ordering::SeqCst);
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        let terminal = &worker.started["terminal"];
        let account = &pair.first;
        recovers(&core, &mut owner, &worker, true).await;
        plan(&core, &pair.project, &[(account, None)], &[], false);
        let reset = now() + 3 * HOUR;
        account.reading(&core, 100, reset);
        check_gates(&core, &pair.project);
        stopped(&core, terminal).await;
        waits_for(&core, "limit").await;
        shows_automatic_recovery(&core, &pair.project, terminal).await;

        under_lock(&core, || {
            account.reading_at(&core, 100, reset, now() - 2 * MINUTE)
        });
        assert_eq!(listed_account(&mut owner, account).await["overage"], "none");
        let mut events = limit_tab_events(&core).await;
        let before = vendor.asked_of(account);
        vendor
            .extra_usage
            .lock()
            .unwrap()
            .insert(account.home.clone(), true);
        vendor.silent.store(superseded, Ordering::SeqCst);
        let args = json!({"account_id":account.id});
        let read = tokio::spawn(async move { owner.req("account.read_limits", args).await });
        let newer = now() - MINUTE;
        if superseded {
            wait("the usage question in flight", || {
                (vendor.asked_of(account) > before).then_some(())
            })
            .await;
            // A newer reading arrived while the client was answering. Set only the numbers here,
            // so the subscription can only hear of new charges from the usage reply's own write.
            under_lock(&core, || account.reading_at(&core, 100, reset, newer));
            vendor.silent.store(false, Ordering::SeqCst);
        }
        ok(&read.await.unwrap());
        assert_eq!(vendor.asked_of(account), before + 1);
        let shown = listed_account(&mut core.owner().await, account).await;
        assert_eq!(shown["overage"], "possible", "{shown}");
        assert_eq!(
            shown["limits"]["read_at"] == timestamp(newer),
            superseded,
            "{shown}"
        );
        assert_eq!(
            limit_answers_for(&mut events, terminal).await,
            vec![json!(false)],
            "the Claude usage read must tell the stopped tab once (superseded={superseded})"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_read_without_a_folder_turn_changes_the_stopped_tabs_answer() {
    if !require_probe() {
        return;
    }
    // Drive the initial recovery look explicitly. This test clears the charge answer to
    // seed a vendor-only confirmation and needs the same episode to stay open during that setup.
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    vendor.updated.store(true, Ordering::SeqCst);
    let account = &pair.first;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let terminal = &worker.started["terminal"];
    recovers(&core, &mut owner, &worker, true).await;
    plan(&core, &pair.project, &[(account, None)], &[], false);
    let reset = now() + 3 * HOUR;
    account.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    stopped(&core, terminal).await;
    looks_until_it_waits_for(&core, "limit").await;

    // With no answer from the person, only the vendor's confirmation allows recovery.
    let change = json!({"account_id":account.id, "overage":"unknown"});
    ok(&owner.req("account.update", change).await);
    let older = now() - 2 * MINUTE;
    under_lock(&core, || account.reading_at(&core, 100, reset, older));
    crate::ipc::control::tests::account_plan::standing::extra_usage::extra_usage_for(
        &vendor, &mut owner, account, false,
    )
    .await;
    let confirmed = listed_account(&mut owner, account).await;
    assert_eq!(confirmed["overage"], "none", "{confirmed}");
    assert_eq!(
        confirmed["extra_charges"]["source"], "claude_usage",
        "{confirmed}"
    );
    shows_automatic_recovery(&core, &pair.project, terminal).await;

    under_lock(&core, || account.reading_at(&core, 100, reset, older));
    let mut events = limit_tab_events(&core).await;
    let before = vendor.asked_of(account);
    // Closing folder admission makes the reader reach no_claude_answer without
    // another vendor reply. The rest of the core is still available to the window.
    core.service().accounts.folders.begin_stop();
    ok(&owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await);
    assert_eq!(vendor.asked_of(account), before);
    let unconfirmed = listed_account(&mut owner, account).await;
    assert_eq!(unconfirmed["overage"], "unknown", "{unconfirmed}");
    assert_eq!(
        unconfirmed["extra_charges"]["last_known"]["check_failed"], true,
        "{unconfirmed}"
    );
    assert_eq!(
        limit_answers_for(&mut events, terminal).await,
        vec![json!(false)],
        "the unsuccessful Claude read must tell the stopped tab once"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_recovery_outlives_a_cleared_charge_answer_and_resumes_after_a_clean_read() {
    if !require_probe() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    vendor.updated.store(true, Ordering::SeqCst);
    let account = &pair.first;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let terminal = &worker.started["terminal"];
    let role = worker.started["role"]["id"].as_str().unwrap();
    recovers(&core, &mut owner, &worker, true).await;
    plan(&core, &pair.project, &[(account, None)], &[], false);
    let reset = now() + 3 * HOUR;
    vendor.says(100, reset);
    account.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    stopped(&core, terminal).await;
    let service = core.service();
    looks_until_it_waits_for(&core, "limit").await;

    let episode = || store(&core).lock().unwrap().open_episode(role).unwrap();
    let original = episode().unwrap();
    let checked = original.checked_at.unwrap();
    wait("the account edit is newer than the recovery check", || {
        (now() > checked).then_some(())
    })
    .await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":"unknown"}),
        )
        .await);
    crate::supervisor::duty::tick(&service);
    let waiting = episode().expect("clearing the answer keeps the same recovery open");
    assert_eq!(waiting.id, original.id);
    assert_eq!(waiting.wait_reason.as_deref(), Some("limit"));
    assert!(terminal_generation(&core, terminal, 2).is_none());

    under_lock(&core, || {
        account.reading_at(&core, 100, reset, now() - 2 * MINUTE)
    });
    vendor.says(20, reset);
    crate::ipc::control::tests::account_plan::standing::extra_usage::extra_usage_for(
        &vendor, &mut owner, account, false,
    )
    .await;
    assert_eq!(listed_account(&mut owner, account).await["overage"], "none");
    crate::supervisor::duty::tick(&service);
    wait(
        "the same agent comes back on the now confirmed account",
        || terminal_generation(&core, terminal, 2),
    )
    .await;
    assert!(terminal_generation(&core, terminal, 3).is_none());
}

async fn a_read_after_the_stopped_tabs_charge_answer_aged_out(credits: Value, expected: &str) {
    charge_answer_after_expiry(credits, expected, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_pass_after_the_failed_read_does_not_repeat_the_tab() {
    charge_answer_after_expiry(Value::Null, "unknown", true).await;
}

async fn charge_answer_after_expiry(credits: Value, expected: &str, step: bool) {
    let config = if step {
        "recovery_tick_ms = 600000\n"
    } else {
        RECOVERY
    };
    let core = Core::start_fixture(FakeContainment::Cgroup, config, None);
    let launches = fake_codex(&core);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "only").await;
    account.catalogue(&["gpt-6.2-sol"]);
    crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &account);
    account.reading(&core, 20, now() + HOUR);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    codex_notify(&mut owner, terminal, &launch.session).await;
    set_reset_recovery(&core, &mut owner, &started["role"]["id"], true).await;

    use crate::ipc::control::tests::account_plan::extra_usage::store_program_no;
    store_program_no(&core, &account, now() - MINUTE);
    let reset = now() + 3 * HOUR;
    account.reading(&core, 100, reset);
    check_gates(&core, &project);
    stopped(&core, terminal).await;
    if step {
        looks_until_it_waits_for(&core, "limit").await;
    } else {
        waits_for(&core, "limit").await;
    }
    let confirmed = listed_account(&mut owner, &account).await;
    assert_eq!(confirmed["overage"], "none", "{confirmed}");
    assert_eq!(
        confirmed["extra_charges"]["source"], "codex_credits",
        "{confirmed}"
    );
    shows_automatic_recovery(&core, &project, terminal).await;
    let mut events = limit_tab_events(&core).await;

    let aged = now() - 6 * MINUTE;
    store_program_no(&core, &account, aged);
    under_lock(&core, || account.reading_at(&core, 100, reset, aged));
    let expired = listed_account(&mut owner, &account).await;
    assert_eq!(expired["overage"], "unknown", "{expired}");
    let requests = codex_probe(&core, credits);
    ok(&owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let after = listed_account(&mut owner, &account).await;
    assert_eq!(after["overage"], expected, "{after}");
    // The wire omits check_failed after a successful read.
    let last_known: crate::wire::accounts::LastKnownExtraCharges =
        serde_json::from_value(after["extra_charges"]["last_known"].clone()).unwrap();
    assert_eq!(last_known.check_failed, expected == "unknown", "{after}");
    if expected == "unknown" {
        if step {
            // Drain only after the writer has published the change away from the timed wait.
            looks_until_it_waits_for(&core, "extra_charges_unanswered").await;
            let service = core.service();
            wait("the recovery writer finished", || {
                service.recovery.try_writer().map(drop)
            })
            .await;
        }
        let updates = limit_updates_for(&mut events, terminal).await;
        assert!(
            !updates.is_empty(),
            "the failed read must update the subscribed tab"
        );
        assert_eq!(limit_answers(&updates), vec![json!(false); updates.len()]);
        for pair in updates.windows(2) {
            let before = pair[0]["data"]["terminal"].as_object().unwrap();
            let after = pair[1]["data"]["terminal"].as_object().unwrap();
            let changed: std::collections::BTreeSet<_> = before
                .keys()
                .chain(after.keys())
                .filter(|key| before.get(*key) != after.get(*key))
                .collect();
            println!("Consecutive terminal updates changed fields {changed:?}");
            assert!(
                !changed.is_empty(),
                "identical terminal update after failed charge check"
            );
        }
        return;
    }
    assert_eq!(
        limit_answers_for(&mut events, terminal).await,
        vec![json!(false)],
        "the read must update the subscribed tab after charge evidence expires"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_reporting_credits_updates_the_stopped_tab_after_charge_evidence_expires() {
    a_read_after_the_stopped_tabs_charge_answer_aged_out(
        json!({"hasCredits":true, "balance":"14", "unlimited":false}),
        "possible",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_charge_check_updates_the_stopped_tab_after_charge_evidence_expires() {
    a_read_after_the_stopped_tabs_charge_answer_aged_out(Value::Null, "unknown").await;
}
