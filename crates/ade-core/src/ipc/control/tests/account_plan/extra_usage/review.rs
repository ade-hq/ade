use super::super::holds::store;
use super::*;

const EXPIRY_MS: i64 = 1_500;
const ZERO: &str = r#"{"hasCredits":false,"balance":"0","unlimited":false}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_unknown_retracts_the_previous_confirmation_of_top_up_off() {
    let core = core();
    let _vendor = codex_probe(&core, serde_json::from_str(ZERO).unwrap());
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
    read(&mut owner, &account).await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "none");

    ok(&owner
        .req(
            "account.update",
            json!({
                "account_id":account.id, "overage":"unknown"
            }),
        )
        .await);
    read(&mut owner, &account).await;
    let view = listed(&mut owner, &account).await;
    assert_eq!(view["overage"], "unknown");
    assert_eq!(view["extra_charges"]["ask_codex_top_up"], true);
}

async fn check_after_the_sign_in_command(core: &Core, account: &Account) {
    let service = core.service();
    let id = account.id.clone();
    tokio::task::spawn_blocking(move || {
        service.sign_in_tab_exited(&id, Some(&ade_platform::ExitStatus::UnixCode { code: 0 }))
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_silence_never_revives_the_no_that_the_program_contradicted() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(true)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
    read(&mut owner, &account).await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");

    vendor.auth_silent.store(true, Ordering::SeqCst);
    *vendor.reply.lock().unwrap() = ClaudeReply::Silent;
    check_after_the_sign_in_command(&core, &account).await;
    let silent = listed(&mut owner, &account).await;
    assert_eq!(silent["sign_in"]["state"], "unknown");
    assert_eq!(silent["overage"], "possible");
    assert_eq!(notices(&core, &account), 1);

    vendor.auth_silent.store(false, Ordering::SeqCst);
    *vendor.reply.lock().unwrap() = ClaudeReply::Missing;
    let args = json!({"account_id":account.id});
    ok(&owner.req("account.check_sign_in", args).await);
    let restored = listed(&mut owner, &account).await;
    assert_eq!(restored["sign_in"]["state"], "signed_in");
    assert_eq!(restored["overage"], "possible");
    assert_eq!(notices(&core, &account), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_silence_keeps_the_top_up_answer_for_the_same_sign_in() {
    let core = core();
    let _vendor = codex_probe(&core, serde_json::from_str(ZERO).unwrap());
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
    read(&mut owner, &account).await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "none");

    let silent = account.home.join("no-status-answer");
    fs::write(&silent, []).unwrap();
    check_after_the_sign_in_command(&core, &account).await;
    assert_eq!(
        listed(&mut owner, &account).await["sign_in"]["state"],
        "unknown"
    );
    fs::remove_file(silent).unwrap();

    let args = json!({"account_id":account.id});
    ok(&owner.req("account.check_sign_in", args).await);
    read(&mut owner, &account).await;
    let restored = listed(&mut owner, &account).await;
    assert_eq!(restored["sign_in"]["state"], "signed_in");
    assert_eq!(restored["overage"], "none");
    assert_eq!(restored["extra_charges"]["codex_top_up"], "off");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_claude_no_is_unchecked_and_the_next_yes_notifies_again() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("reading_min_interval_ms = 1\nlimit_fresh_ms = {EXPIRY_MS}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(true)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
    read(&mut owner, &account).await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
    assert_eq!(notices(&core, &account), 1);

    *vendor.reply.lock().unwrap() = ClaudeReply::Enabled(json!(false));
    read(&mut owner, &account).await;
    let off = listed(&mut owner, &account).await;
    assert_eq!(off["overage"], "none");
    let checked = crate::wire::accounts::parse_limit_timestamp(
        off["extra_charges"]["checked_at"].as_str().unwrap(),
    )
    .unwrap();
    wait(
        "the age of the recorded false reply passes the freshness bound",
        || (now() > checked + EXPIRY_MS).then_some(()),
    )
    .await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "unknown");

    *vendor.reply.lock().unwrap() = ClaudeReply::Enabled(json!(true));
    read(&mut owner, &account).await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
    assert_eq!(notices(&core, &account), 2);
}

async fn person_presses_start(all_accounts: bool, reply: ClaudeReply, starts: bool) {
    if !claude_usage_is_supported() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("reading_min_interval_ms = 1\nlimit_fresh_ms = {EXPIRY_MS}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    if all_accounts {
        works_on_all(&core, &project);
    } else {
        plan(&core, &project, &[(&account, None)], &[], false);
    }
    read(&mut owner, &account).await;
    let checked = listed(&mut owner, &account).await;
    assert_eq!(checked["overage"], "none");
    let at = checked["extra_charges"]["checked_at"].as_str().unwrap();
    let checked = crate::wire::accounts::parse_limit_timestamp(at).unwrap();
    wait("the account's reported answer has expired", || {
        (now() > checked + EXPIRY_MS).then_some(())
    })
    .await;
    let expired = listed(&mut owner, &account).await;
    assert_eq!(expired["overage"], "unknown");
    assert_eq!(expired["extra_charges"]["last_known"]["overage"], "none");
    assert_eq!(expired["extra_charges"]["last_known"]["checked_at"], at);
    assert_ne!(expired["extra_charges"]["last_known"]["check_failed"], true);

    *vendor.reply.lock().unwrap() = reply;
    let before = vendor.reads.load(Ordering::SeqCst);
    let mut window = directory_test_picker(&core).await;
    ok(&window
        .req(
            "account.plan.preview",
            json!({"project_id":project, "target":"new_agent", "client":"claude_code"}),
        )
        .await);
    assert_eq!(vendor.reads.load(Ordering::SeqCst), before, "preview");
    let response = start(&mut owner, &project, "worker").await;
    assert_eq!(
        vendor.reads.load(Ordering::SeqCst),
        before + 1,
        "{response}"
    );
    if starts {
        assert_account(ok(&response), &account);
        wait("the plan's Claude process starts", || {
            (vendor.launches.load(Ordering::SeqCst) == 1).then_some(())
        })
        .await;
        let response = owner
            .req("pick.history", json!({"project_id":project, "limit":20}))
            .await;
        let entries = ok(&response)["entries"].as_array().unwrap();
        assert!(
            entries.iter().any(|entry| {
                entry["record"]["result"]["selection"]["account_id"] == account.id
            }),
            "{response}"
        );
    } else {
        assert_eq!(response["error"]["code"], "no_account", "{response}");
        let view = listed(&mut owner, &account).await;
        assert_eq!(view["overage"], "unknown");
        let last = &view["extra_charges"]["last_known"];
        assert_eq!(last["overage"], "none");
        assert_eq!(last["checked_at"], at);
        assert_eq!(last["check_failed"], true);
        assert_eq!(vendor.launches.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_listed_plan_renews_a_no_before_starting() {
    person_presses_start(false, ClaudeReply::Enabled(json!(false)), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_all_accounts_plan_renews_a_no_before_unchecked_fallback() {
    person_presses_start(true, ClaudeReply::Enabled(json!(false)), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_listed_plan_refuses_when_the_latest_check_has_no_extra_charge_answer() {
    person_presses_start(false, ClaudeReply::Missing, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_listed_plan_reads_a_new_account_before_starting() {
    first_pressed_read(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_listed_plan_reads_missing_charges_even_with_fresh_limits() {
    first_pressed_read(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_first_read_returns_the_listed_plan_refusal_after_one_budget() {
    first_pressed_read(false, true).await;
}

async fn first_pressed_read(has_limits: bool, silent: bool) {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    plan(&core, &project, &[(&account, None)], &[], false);
    if has_limits {
        account.reading(&core, 20, now() + HOUR_MS);
    }
    let account_before = listed(&mut owner, &account).await;
    assert_eq!(account_before["sign_in"]["state"], "signed_in");
    assert_eq!(account_before["overage"], "unknown");
    assert_eq!(account_before["limits"].is_object(), has_limits);
    let release = Arc::new(AtomicBool::new(false));
    if silent {
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release.clone(),
            enabled: false,
        };
    }
    let before = vendor.reads.load(Ordering::SeqCst);

    let pressed_at = Instant::now();
    let response = tokio::time::timeout(
        Duration::from_secs(7),
        start(&mut owner, &project, "worker"),
    )
    .await;
    release.store(true, Ordering::SeqCst);
    let response = response.expect("the pressed read has one five-second budget");
    assert_eq!(
        vendor.reads.load(Ordering::SeqCst),
        before + 1,
        "{response}"
    );
    if silent {
        assert!(pressed_at.elapsed() >= Duration::from_secs(5));
        assert_eq!(response["error"]["code"], "no_account", "{response}");
        assert_eq!(vendor.launches.load(Ordering::SeqCst), 0);
    } else {
        assert_account(ok(&response), &account);
    }
}

async fn recorded_answer_expires(owner: &mut Client, account: &Account) {
    let checked = listed(owner, account).await;
    let checked = crate::wire::accounts::parse_limit_timestamp(
        checked["extra_charges"]["checked_at"].as_str().unwrap(),
    )
    .unwrap();
    wait("the recorded answer has expired", || {
        (now() > checked + EXPIRY_MS).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_listed_account_goes_first_without_asking_the_stale_one() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("reading_min_interval_ms = 1\nlimit_fresh_ms = {EXPIRY_MS}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    let second = register_with_home(
        &core,
        &mut owner,
        AccountClient::ClaudeCode,
        "unknown",
        "second",
    )
    .await;
    plan(
        &core,
        &project,
        &[(&first, None), (&second, None)],
        &[],
        false,
    );
    read(&mut owner, &first).await;
    recorded_answer_expires(&mut owner, &first).await;
    read(&mut owner, &second).await;
    let before = vendor.reads.load(Ordering::SeqCst);

    let response = start(&mut owner, &project, "worker").await;
    assert_account(ok(&response), &second);
    assert_eq!(vendor.reads.load(Ordering::SeqCst), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_yes_still_sends_the_person_to_the_money_decision() {
    pressed_after_expired_yes(ClaudeReply::Silent, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_plan_starts_when_the_program_replaces_an_expired_yes_with_no() {
    pressed_after_expired_yes(ClaudeReply::Enabled(json!(false)), true).await;
}

async fn pressed_after_expired_yes(reply: ClaudeReply, starts: bool) {
    if !claude_usage_is_supported() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("reading_min_interval_ms = 1\nlimit_fresh_ms = {EXPIRY_MS}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(true)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    works_on_all(&core, &project);
    read(&mut owner, &account).await;
    recorded_answer_expires(&mut owner, &account).await;
    *vendor.reply.lock().unwrap() = reply;
    let before = vendor.reads.load(Ordering::SeqCst);

    let preview = super::super::all_accounts::shown(&core, &project).await;
    assert!(preview["next"].is_null(), "{preview}");
    assert_eq!(preview["reason"], "metered", "{preview}");
    assert_eq!(
        preview["skipped"],
        json!([{"account_id":account.id, "reason":"metered"}]),
        "{preview}"
    );
    let response = start(&mut owner, &project, "worker").await;
    assert_eq!(
        vendor.reads.load(Ordering::SeqCst),
        before + 1,
        "{response}"
    );
    if starts {
        assert_account(ok(&response), &account);
    } else {
        let error = &response["error"];
        assert_eq!(error["code"], "no_account", "{response}");
        let candidate = &error["details"]["candidates"][0];
        assert_eq!(candidate["account_id"], account.id, "{response}");
        assert_eq!(candidate["reasons"][0], "metered", "{response}");
        assert_eq!(vendor.launches.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_refresh_uses_one_pressed_budget_and_a_late_yes_leaves_the_agent_running() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("reading_min_interval_ms = 1\nlimit_fresh_ms = {EXPIRY_MS}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    works_on_all(&core, &project);
    read(&mut owner, &account).await;
    recorded_answer_expires(&mut owner, &account).await;
    let release = Arc::new(AtomicBool::new(false));
    *vendor.reply.lock().unwrap() = ClaudeReply::Held {
        release: release.clone(),
        enabled: true,
    };
    let before = vendor.reads.load(Ordering::SeqCst);

    let pressed_at = Instant::now();
    let response = tokio::time::timeout(
        Duration::from_secs(7),
        start(&mut owner, &project, "worker"),
    )
    .await
    .expect("the press returns after its five-second budget, while the vendor is still silent");
    let started = ok(&response);
    assert_account(started, &account);
    assert_eq!(vendor.reads.load(Ordering::SeqCst), before + 1);
    assert!(pressed_at.elapsed() >= Duration::from_secs(5));
    assert_eq!(notices(&core, &account), 0);

    release.store(true, Ordering::SeqCst);
    wait(
        "the answer arrived after the start and told the person once",
        || (notices(&core, &account) == 1).then_some(()),
    )
    .await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
    assert!(terminal_generation(&core, &started["terminal"], 1).is_some());
    assert_eq!(vendor.launches.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claudes_old_no_does_not_return_after_a_new_sign_in() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(true)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
    read(&mut owner, &account).await;
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
    *vendor.reply.lock().unwrap() = ClaudeReply::Missing;
    check_after_the_sign_in_command(&core, &account).await;
    let pending = listed(&mut owner, &account).await;
    assert_eq!(pending["sign_in"]["state"], "signed_in");
    assert_eq!(pending["overage"], "unknown");
    *vendor.reply.lock().unwrap() = ClaudeReply::Enabled(json!(false));
    read(&mut owner, &account).await;
    let checked = listed(&mut owner, &account).await;
    assert_eq!(checked["overage"], "none");
    assert_eq!(checked["extra_charges"]["source"], "claude_usage");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_keeps_the_persons_no_until_a_different_subscription_sign_in() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
    read(&mut owner, &account).await;

    let args = json!({"account_id":account.id});
    ok(&owner.req("account.check_sign_in", args).await);
    let still = listed(&mut owner, &account).await;
    assert_eq!(still["sign_in"]["method"], "claude.ai");
    assert_eq!(still["overage"], "none", "{still}");
    assert_eq!(still["extra_charges"]["source"], "claude_usage", "{still}");

    *vendor.reply.lock().unwrap() = ClaudeReply::Missing;
    *vendor.auth_method.lock().unwrap() = "api_key";
    check_after_the_sign_in_command(&core, &account).await;
    let key = listed(&mut owner, &account).await;
    assert_eq!(key["sign_in"]["method"], "api_key", "{key}");
    assert_eq!(key["overage"], "none", "{key}");
    assert_eq!(key["extra_charges"]["source"], "person", "{key}");
    assert!(key["extra_charges"]["last_known"].is_null(), "{key}");

    *vendor.auth_method.lock().unwrap() = "claude.ai";
    let before = vendor.reads.load(Ordering::SeqCst);
    check_after_the_sign_in_command(&core, &account).await;
    let plan = listed(&mut owner, &account).await;
    assert_eq!(plan["sign_in"]["method"], "claude.ai", "{plan}");
    assert_eq!(plan["overage"], "unknown", "{plan}");
    assert_eq!(vendor.reads.load(Ordering::SeqCst), before + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_expiry_keeps_top_up_for_the_same_identified_sign_in() {
    let core = core();
    let _vendor = codex_probe(&core, serde_json::from_str(ZERO).unwrap());
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
    read(&mut owner, &account).await;
    {
        let handle = store(&core);
        let mut store = handle.lock().unwrap();
        let mut row = store.account(&account.id).unwrap().unwrap();
        assert!(row.account.sign_in.identity.is_some());
        let mut expired = row.account.sign_in.clone();
        expired.state = crate::wire::accounts::SignInState::Expired;
        expired.identity = None;
        store
            .save_account_sign_in(&mut row, expired, now())
            .unwrap();
    }
    check_after_the_sign_in_command(&core, &account).await;
    read(&mut owner, &account).await;
    let restored = listed(&mut owner, &account).await;
    assert_eq!(restored["sign_in"]["state"], "signed_in");
    assert_eq!(restored["extra_charges"]["codex_top_up"], "off");
    assert_eq!(restored["overage"], "none");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_dont_know_retracts_a_saved_no() {
    let core = core();
    let _vendor = codex_probe(&core, serde_json::from_str(ZERO).unwrap());
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
    read(&mut owner, &account).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": account.id, "codex_top_up": "dont_know"}),
        )
        .await);
    let answer = listed(&mut owner, &account).await;
    assert_eq!(answer["overage"], "unknown");
    assert_eq!(answer["extra_charges"]["codex_top_up"], "dont_know");
    assert_ne!(answer["extra_charges"]["ask_codex_top_up"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_charge_note_distinguishes_a_person_a_fresh_reading_and_an_old_sign_in() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Missing);
    let mut owner = core.owner().await;
    let personal = register(&core, &mut owner, AccountClient::ClaudeCode, "possible").await;
    let shown = listed(&mut owner, &personal).await;
    assert_eq!(shown["overage"], "possible");
    assert_eq!(shown["extra_charges"]["source"], "person");
    assert!(shown["extra_charges"]["checked_at"].is_null());
    assert!(shown["extra_charges"]["last_known"].is_null());

    let account = register_with_home(
        &core,
        &mut owner,
        AccountClient::ClaudeCode,
        "unknown",
        "program-answer",
    )
    .await;
    for (enabled, answer) in [(false, "none"), (true, "possible")] {
        *vendor.reply.lock().unwrap() = ClaudeReply::Enabled(json!(enabled));
        read(&mut owner, &account).await;
        let shown = listed(&mut owner, &account).await;
        let note = &shown["extra_charges"];
        assert_eq!(shown["overage"], answer);
        assert_eq!(note["source"], "claude_usage");
        assert!(note["checked_at"].is_string());
        assert_eq!(note["last_known"]["checked_at"], note["checked_at"]);
        assert_eq!(note["last_known"]["overage"], answer);
    }

    let old = now() - HOUR_MS / 10;
    core.db()
        .execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence, '$.program.at', ?2) WHERE id = ?1",
            params![account.id, old],
        )
        .unwrap();
    let shown = listed(&mut owner, &account).await;
    assert_eq!(shown["overage"], "possible");
    assert!(shown["extra_charges"]["checked_at"].is_null());
    assert_eq!(
        shown["extra_charges"]["last_known"]["checked_at"],
        timestamp(old)
    );

    *vendor.reply.lock().unwrap() = ClaudeReply::Missing;
    check_after_the_sign_in_command(&core, &account).await;
    let shown = listed(&mut owner, &account).await;
    assert_eq!(shown["overage"], "unknown");
    assert!(shown["extra_charges"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_stale_accounts_share_the_five_second_wait_of_one_press() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    let second = register_with_home(
        &core,
        &mut owner,
        AccountClient::ClaudeCode,
        "unknown",
        "second",
    )
    .await;
    plan(
        &core,
        &project,
        &[(&first, None), (&second, None)],
        &[],
        false,
    );
    for account in [&first, &second] {
        read(&mut owner, account).await;
        assert_eq!(listed(&mut owner, account).await["overage"], "none");
        core.db().execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence, '$.program.at', ?2) WHERE id = ?1",
            params![account.id, now() - HOUR_MS / 10],
        ).unwrap();
    }
    let release_first = Arc::new(AtomicBool::new(false));
    let release_second = Arc::new(AtomicBool::new(false));
    *vendor.reply.lock().unwrap() = ClaudeReply::Held {
        release: release_first.clone(),
        enabled: true,
    };
    let before = vendor.reads.load(Ordering::SeqCst);
    let send = async {
        wait("the first charge question", || {
            (vendor.reads.load(Ordering::SeqCst) > before).then_some(())
        })
        .await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release_second.clone(),
            enabled: false,
        };
        release_first.store(true, Ordering::SeqCst);
    };
    let pressed_at = Instant::now();
    let (answer, ()) = tokio::join!(
        tokio::time::timeout(
            Duration::from_secs(7),
            start(&mut owner, &project, "worker")
        ),
        send,
    );
    release_second.store(true, Ordering::SeqCst);
    let answer = answer.expect("the second account shares the first account's five seconds");
    assert!(pressed_at.elapsed() >= Duration::from_secs(5));
    assert_eq!(vendor.reads.load(Ordering::SeqCst), before + 2);
    assert_eq!(answer["error"]["code"], "no_account", "{answer}");
    assert_eq!(vendor.launches.load(Ordering::SeqCst), 0);
}

/// The answer about extra charges is older than a start accepts.
fn charges_are_old(core: &Core, account: &Account) {
    let old = "UPDATE accounts SET extra_charge_evidence =
        json_set(extra_charge_evidence, '$.program.at', ?2) WHERE id = ?1";
    let changed = core
        .db()
        .execute(old, params![account.id, now() - HOUR_MS / 10]);
    assert_eq!(changed.unwrap(), 1);
}

async fn wait_for_account_gate(core: &Core, account: &Account) {
    wait(
        "the stopped account's periodic gate check to finish",
        || (!core.service().pty.test_account_gate_pending(&account.id)).then_some(()),
    )
    .await;
}

fn assert_charges_are_old(core: &Core, account: &Account, scene: &str) {
    let service = core.service();
    let row = store(core)
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let observed = row
        .charges
        .evidence
        .program
        .expect("the recorded charge answer");
    let age = now() - observed.at;
    assert!(
        age > service.accounts.limits.fresh_ms,
        "{scene}: fresh charge answer before the press: {:?}, age {age} ms",
        observed.answer
    );
}

/// The agent `worker` after a start by the plan. The person has stopped it.
async fn worker_at_rest(owner: &mut Client, vendor: &ClaudeProbe, project: &str) -> Value {
    let started = ok(&start(owner, project, "worker").await).clone();
    wait("the first Claude process", || {
        (vendor.launches.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    started
}

/// Event: the person starts an agent again, and its account is asked about extra charges. Meanwhile
/// they stop the agent in another window, or remove it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_extra_charges_are_checked_wins_over_the_start() {
    if !claude_usage_is_supported() {
        return;
    }
    for (op, refusal) in [("agent.stop", "interrupted"), ("role.remove", "not_found")] {
        let core = core();
        let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
        works_on_all(&core, &project);
        read(&mut owner, &account).await;
        let started = worker_at_rest(&mut owner, &vendor, &project).await;
        charges_are_old(&core, &account);
        let release = Arc::new(AtomicBool::new(false));
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release.clone(),
            enabled: false,
        };
        let before = vendor.reads.load(Ordering::SeqCst);
        let mut window = core.owner().await;
        let press = tokio::spawn(async move { start(&mut window, &project, "worker").await });
        wait("the charge question", || {
            (vendor.reads.load(Ordering::SeqCst) > before).then_some(())
        })
        .await;

        let args = if op == "agent.stop" {
            stop(&started)
        } else {
            json!({"role_id": started["role"]["id"]})
        };
        ok(&owner.mutation(op, args, Uuid::now_v7()).await);
        assert!(!press.is_finished(), "{op}: the press waits for the answer");
        release.store(true, Ordering::SeqCst);

        let answer = press.await.unwrap();
        assert_eq!(
            answer["error"]["code"], refusal,
            "the start goes on after {op}: {answer}"
        );
        assert_eq!(vendor.launches.load(Ordering::SeqCst), 1, "{op}");
    }
}

async fn wait_for_refusal_question(
    vendor: &ClaudeProbe,
    reads_before: usize,
    launches_before: usize,
    press: &mut tokio::task::JoinHandle<Value>,
    scene: &str,
) {
    let vendor_event = async {
        loop {
            let launched = vendor.launches.load(Ordering::SeqCst) > launches_before;
            if vendor.reads.load(Ordering::SeqCst) > reads_before {
                return true;
            }
            if launched {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let question_bound = BOUND * 2;
    tokio::select! {
        biased;
        asked = vendor_event => {
            if !asked {
                let answer = if press.is_finished() {
                    Some((&mut *press).await.unwrap())
                } else {
                    None
                };
                panic!("{scene}: started without a question to the client; press answer: {answer:?}");
            }
        }
        answer = &mut *press => {
            let answer = answer.unwrap();
            if vendor.reads.load(Ordering::SeqCst) > reads_before {
                panic!("{scene}: the press answered before the interruption: {answer}");
            }
            let event = if answer["ok"] == true { "started" } else { "answered" };
            panic!("{scene}: {event} without a question to the client; press answer: {answer}");
        }
        _ = tokio::time::sleep(question_bound) => {
            panic!("{scene}: no question to the client after {} s; the press is still pending", question_bound.as_secs());
        }
    }
}

/// What happens to the agent while the client is asked and says nothing.
#[derive(Clone, Copy, Debug)]
enum Meanwhile {
    Stopped,
    Removed,
    Renamed,
    Nothing,
}

/// The answer to a person's press whose question ends as a refusal. `chosen`: on the account they
/// chose, which is used up by old numbers; without it by the plan, whose account has an old answer
/// about extra charges. Beside it, whether the press has chosen again.
async fn refused_after_a_question(op: &str, chosen: bool, meanwhile: Meanwhile) -> (Value, bool) {
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    plan(&core, &project, &[(&account, None)], &[], false);
    read(&mut owner, &account).await;
    let started = worker_at_rest(&mut owner, &vendor, &project).await;
    let role = started["role"]["id"].clone();
    wait_for_account_gate(&core, &account).await;
    if chosen {
        account.reading_at(&core, 100, now() + HOUR_MS, now() - HOUR_MS / 10);
        super::super::choice::choose(&core, &role, &account);
    } else {
        charges_are_old(&core, &account);
    }
    let release = Arc::new(AtomicBool::new(false));
    *vendor.reply.lock().unwrap() = ClaudeReply::Held {
        release: release.clone(),
        enabled: false,
    };
    let before = vendor.reads.load(Ordering::SeqCst);
    let launches_before = vendor.launches.load(Ordering::SeqCst);
    let gate = matches!(meanwhile, Meanwhile::Renamed).then(|| core.service().pty.park_choice());
    let mut window = core.owner().await;
    let restart = json!({"role_id": role, "expect_generation": 1, "grace_ms": 0,
        "session": "new"});
    let restarts = op == "agent.relaunch";
    let scene = format!("{op}, chosen={chosen}, meanwhile={meanwhile:?}");
    if !chosen {
        assert_charges_are_old(&core, &account, &scene);
    }
    let mut press = tokio::spawn(async move {
        if restarts {
            let id = Uuid::now_v7();
            window.mutation("agent.relaunch", restart, id).await
        } else {
            start(&mut window, &project, "worker").await
        }
    });
    wait_for_refusal_question(&vendor, before, launches_before, &mut press, &scene).await;
    match meanwhile {
        Meanwhile::Stopped => {
            let stop = stop(&started);
            ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
        }
        Meanwhile::Removed => {
            let id = json!({"role_id": role});
            ok(&owner.mutation("role.remove", id, Uuid::now_v7()).await);
        }
        Meanwhile::Renamed => {
            let title = "UPDATE roles SET title = 'renamed' WHERE id = ?1";
            assert_eq!(core.db().execute(title, [role.as_str()]).unwrap(), 1);
        }
        Meanwhile::Nothing => {}
    }
    assert!(!press.is_finished(), "{op}: the press waits for the answer");
    let mut again = false;
    if let Some(gate) = gate {
        again = wait("the press to choose again or to end", || {
            let parks = gate.parks_within(Duration::ZERO);
            (parks || press.is_finished()).then_some(parks)
        })
        .await;
        gate.open();
    }
    let answer = press.await.unwrap();
    release.store(true, Ordering::SeqCst);
    assert_eq!(vendor.launches.load(Ordering::SeqCst), 1, "{op}: {answer}");
    (answer["error"].clone(), again)
}

/// Event: the client says nothing for the five seconds of a press, so the start is refused, by an
/// offer to start anyway where the account is used up. Meanwhile the person has stopped the agent,
/// has removed it, has renamed it, or has done nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_question_wins_over_its_refusal() {
    if !claude_usage_is_supported() {
        return;
    }
    for (op, chosen) in [
        ("agent.start", true),
        ("agent.relaunch", true),
        ("agent.start", false),
        ("agent.relaunch", false),
    ] {
        let ((stopped, _), (removed, _), (renamed, again), (nothing, _)) = tokio::join!(
            refused_after_a_question(op, chosen, Meanwhile::Stopped),
            refused_after_a_question(op, chosen, Meanwhile::Removed),
            refused_after_a_question(op, chosen, Meanwhile::Renamed),
            refused_after_a_question(op, chosen, Meanwhile::Nothing),
        );
        let refusal = if chosen {
            "account_unusable"
        } else {
            "no_account"
        };
        assert_eq!(
            [
                &stopped["code"],
                &removed["code"],
                &renamed["code"],
                &nothing["code"]
            ],
            ["interrupted", "not_found", refusal, refusal],
            "{op}, an account of their choice {chosen}: the refusal goes out first: {stopped}"
        );
        assert!(again, "{op}: a renamed agent is not chosen for again");
        for refused in [&renamed, &nothing] {
            let offer = &refused["details"]["confirm_full_limit"]["read_at"];
            assert_eq!(offer.is_string(), chosen, "{op}: the offer: {refused}");
        }
    }
}

/// Event: the agent gets another title while the first account is asked about extra charges, so the
/// press chooses again. By then the first account is on hold, and the second one stays silent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_chooses_again_waits_five_seconds_for_charges_in_all() {
    if !claude_usage_is_supported() {
        return;
    }
    for op in ["agent.start", "agent.relaunch"] {
        let core = core();
        let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
        let mut owner = core.owner().await;
        let project = core.project("team");
        let client = AccountClient::ClaudeCode;
        let first = register(&core, &mut owner, client, "unknown").await;
        let second = register_with_home(&core, &mut owner, client, "unknown", "second").await;
        let both = [(&first, None), (&second, None)];
        plan(&core, &project, &both, &[], false);
        for account in [&first, &second] {
            read(&mut owner, account).await;
        }
        let started = worker_at_rest(&mut owner, &vendor, &project).await;
        for account in [&first, &second] {
            charges_are_old(&core, account);
        }
        let [release_first, release_second] = [(); 2].map(|()| Arc::new(AtomicBool::new(false)));
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release_first.clone(),
            enabled: false,
        };
        let before = vendor.reads.load(Ordering::SeqCst);
        let gate = core.service().pty.park_choice();
        let role = started["role"]["id"].clone();
        let args = json!({"role_id": role, "expect_generation": 1, "grace_ms": 0,
            "session": "new", "by_plan": true});
        let press = tokio::spawn(async move {
            if op == "agent.start" {
                start(&mut owner, &project, "worker").await
            } else {
                owner.mutation(op, args, Uuid::now_v7()).await
            }
        });
        wait("the first charge question", || {
            (vendor.reads.load(Ordering::SeqCst) > before).then_some(())
        })
        .await;
        let title = "UPDATE roles SET title = 'renamed' WHERE id = ?1";
        assert_eq!(core.db().execute(title, [role.as_str()]).unwrap(), 1);
        tokio::time::sleep(Duration::from_secs(3)).await;
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release_second.clone(),
            enabled: false,
        };
        release_first.store(true, Ordering::SeqCst);
        assert!(gate.parks_within(BOUND), "{op}: it does not choose again");
        super::super::holds::write_hold(&store(&core), &first.id, now() + HOUR_MS);
        gate.open();

        let answer = tokio::time::timeout(Duration::from_secs(4), press).await;
        release_second.store(true, Ordering::SeqCst);
        let answer = answer.unwrap_or_else(|_| panic!("{op}: five seconds more for the press"));
        let answer = answer.unwrap();
        assert_eq!(answer["error"]["code"], "no_account", "{op}: {answer}");
        assert_eq!(vendor.reads.load(Ordering::SeqCst), before + 2, "{op}");
        assert_eq!(vendor.launches.load(Ordering::SeqCst), 1, "{op}");
    }
}

/// Event: a person starts an agent on the account they chose, which by its old numbers is used up.
/// It is asked, and meanwhile the agent gets another title and another chosen account, used up by
/// old numbers too. That one stays silent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_account_is_asked_within_the_same_five_seconds() {
    use super::super::choice::choose;

    if !claude_usage_is_supported() {
        return;
    }
    for op in ["agent.start", "agent.relaunch"] {
        let core = core();
        let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
        let mut owner = core.owner().await;
        let project = core.project("team");
        let client = AccountClient::ClaudeCode;
        let first = register(&core, &mut owner, client, "unknown").await;
        let second = register_with_home(&core, &mut owner, client, "unknown", "second").await;
        let both = [(&first, None), (&second, None)];
        plan(&core, &project, &both, &[], false);
        for account in [&first, &second] {
            read(&mut owner, account).await;
        }
        let started = worker_at_rest(&mut owner, &vendor, &project).await;
        let role = started["role"]["id"].clone();
        let old = now() - HOUR_MS / 10;
        for account in [&first, &second] {
            account.reading_at(&core, 100, now() + HOUR_MS, old);
        }
        choose(&core, &role, &first);
        let [release_first, release_second] = [(); 2].map(|()| Arc::new(AtomicBool::new(false)));
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release_first.clone(),
            enabled: false,
        };
        let before = vendor.reads.load(Ordering::SeqCst);
        let gate = core.service().pty.park_choice();
        let args = json!({"role_id": role, "expect_generation": 1, "grace_ms": 0,
            "session": "new"});
        let press = tokio::spawn(async move {
            if op == "agent.start" {
                start(&mut owner, &project, "worker").await
            } else {
                owner.mutation(op, args, Uuid::now_v7()).await
            }
        });
        wait("the question to the first chosen account", || {
            (vendor.reads.load(Ordering::SeqCst) > before).then_some(())
        })
        .await;
        let title = "UPDATE roles SET title = 'renamed' WHERE id = ?1";
        assert_eq!(core.db().execute(title, [role.as_str()]).unwrap(), 1);
        tokio::time::sleep(Duration::from_secs(3)).await;
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release_second.clone(),
            enabled: false,
        };
        release_first.store(true, Ordering::SeqCst);
        assert!(gate.parks_within(BOUND), "{op}: it does not choose again");
        choose(&core, &role, &second);
        gate.open();

        let answer = tokio::time::timeout(Duration::from_secs(4), press).await;
        release_second.store(true, Ordering::SeqCst);
        let answer =
            answer.unwrap_or_else(|_| panic!("{op}: five seconds more for the chosen account"));
        let answer = answer.unwrap();
        let details = &answer["error"]["details"];
        assert_eq!(details["account_id"], second.id, "{op}: {answer}");
        assert_eq!(
            details["confirm_full_limit"]["read_at"],
            timestamp(old),
            "{op}: {answer}"
        );
        assert_eq!(vendor.reads.load(Ordering::SeqCst), before + 2, "{op}");
        assert_eq!(vendor.launches.load(Ordering::SeqCst), 1, "{op}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_expiry_needs_a_new_top_up_answer_when_the_returning_identity_is_unclear() {
    use crate::wire::accounts::{AccountOverage, SignInState};

    for identity in [None, Some("someone-else@example.invalid")] {
        let core = core();
        let _vendor = codex_probe(&core, serde_json::from_str(ZERO).unwrap());
        let mut owner = core.owner().await;
        let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
        read(&mut owner, &account).await;
        let handle = store(&core);
        let mut store = handle.lock().unwrap();
        let mut row = store.account(&account.id).unwrap().unwrap();
        let mut expired = row.account.sign_in.clone();
        expired.state = SignInState::Expired;
        expired.identity = None;
        store
            .save_account_sign_in(&mut row, expired, now())
            .unwrap();
        let expired = store.account(&account.id).unwrap().unwrap();
        assert!(expired.charges.codex_top_up.is_some());
        let mut returned = row.account.sign_in.clone();
        returned.state = SignInState::SignedIn;
        returned.identity = identity.map(str::to_owned);
        store
            .save_account_sign_in(&mut row, returned, now())
            .unwrap();
        let fresh = store.account(&account.id).unwrap().unwrap();
        assert_eq!(fresh.account.overage, AccountOverage::Unknown);
        assert!(fresh.charges.codex_top_up.is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_claude_limits_from_a_recent_question_skip_an_unattended_charge_read() {
    use crate::accounts::moves::BillingCheck;

    if !claude_usage_is_supported() {
        return;
    }
    for (automatic, recently_asked) in [false, true]
        .into_iter()
        .flat_map(|automatic| [false, true].map(|asked| (automatic, asked)))
    {
        let mut core = core();
        let vendor = claude_probe(&core, ClaudeReply::Missing);
        let mut owner = core.owner().await;
        let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
        read(&mut owner, &account).await;
        if !recently_asked {
            core.restart();
            owner = core.owner().await;
            // Keep the quota figures but remove their record of a vendor question.
            let changed = core.db().execute(
                "UPDATE account_readings SET reading = json_remove(reading, '$.asked_at')
                 WHERE account_id = ?1",
                [&account.id],
            );
            assert_eq!(changed.unwrap(), 1);
        }
        let handle = store(&core);
        let row = handle
            .lock()
            .unwrap()
            .account(&account.id)
            .unwrap()
            .unwrap();
        let reading = row.account.limits.as_ref().unwrap();
        assert_eq!(
            reading.source,
            crate::wire::accounts::LimitSource::ClaudeUsageControl
        );
        assert!(reading.age_ms(now()).is_some_and(|age| age < 65_000));
        assert!(row.charges.evidence.program.is_none());
        assert_eq!(
            row.account.overage,
            crate::wire::accounts::AccountOverage::None
        );

        let before = vendor.reads.load(Ordering::SeqCst);
        *vendor.reply.lock().unwrap() = ClaudeReply::Enabled(json!(true));
        let service = core.service();
        let cwd = core.root.path().to_path_buf();
        tokio::task::spawn_blocking(move || {
            let env = service.platform.shells.base_environment(false).unwrap().env;
            let billing = BillingCheck {
                env: &env,
                codex_openai_thread: false,
            };
            if automatic {
                let _ = service.unpressed_route(&row, &cwd, billing);
            } else {
                let _ = service.check_payer(&row, &cwd, billing);
            }
        })
        .await
        .unwrap();
        assert_eq!(
            vendor.reads.load(Ordering::SeqCst),
            before + usize::from(!recently_asked),
            "{automatic}, {recently_asked}"
        );
        let expected = if recently_asked { "none" } else { "possible" };
        assert_eq!(listed(&mut owner, &account).await["overage"], expected);
        assert_eq!(notices(&core, &account), usize::from(!recently_asked));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_pressed_start_checks_the_ceiling_or_first_reading_without_a_second_wait() {
    if !claude_usage_is_supported() {
        return;
    }
    for ceiling in [Some(80), None] {
        let core = core();
        let vendor = claude_probe(&core, ClaudeReply::Missing);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let overage = if ceiling.is_some() { "unknown" } else { "none" };
        let account = register(&core, &mut owner, AccountClient::ClaudeCode, overage).await;
        works_on_all(&core, &project);
        if let Some(ceiling) = ceiling {
            ok(&owner
                .req(
                    "account.update",
                    json!({
                        "account_id": account.id, "limit_ceiling_percent": ceiling,
                    }),
                )
                .await);
        }
        {
            let handle = store(&core);
            let store = handle.lock().unwrap();
            core.db()
                .execute(
                    "DELETE FROM account_readings WHERE account_id = ?1",
                    [&account.id],
                )
                .unwrap();
            assert!(!store.has_given_numbers(&account.id).unwrap());
        }
        let release = Arc::new(AtomicBool::new(false));
        *vendor.reply.lock().unwrap() = ClaudeReply::Held {
            release: release.clone(),
            enabled: false,
        };
        let before = vendor.reads.load(Ordering::SeqCst);
        let started = Instant::now();
        let answer = tokio::time::timeout(
            Duration::from_secs(7),
            start(&mut owner, &project, "worker"),
        )
        .await;
        release.store(true, Ordering::SeqCst);
        let answer = answer.expect("the launch cannot block behind its own unanswered reading");
        assert!(started.elapsed() >= Duration::from_secs(5), "{answer}");
        assert_eq!(vendor.reads.load(Ordering::SeqCst), before + 1, "{answer}");
        if ceiling.is_some() {
            assert_eq!(
                answer["error"]["details"]["reason"], "ceiling_unknown",
                "{answer}"
            );
            assert_eq!(vendor.launches.load(Ordering::SeqCst), 0);
        } else {
            assert_account(ok(&answer), &account);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unidentified_codex_return_asks_again_about_top_up() {
    use crate::{store::Change, wire::accounts::SignInState};

    for had_sign_in in [true, false] {
        let core = core();
        let _vendor = codex_probe(&core, serde_json::from_str(ZERO).unwrap());
        let mut owner = core.owner().await;
        let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
        {
            let handle = store(&core);
            let mut store = handle.lock().unwrap();
            let mut row = store.account(&account.id).unwrap().unwrap();
            row.charges.evidence = Default::default();
            row.account.sign_in.identity = None;
            if !had_sign_in {
                row.account.sign_in.state = SignInState::Unknown;
            }
            store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
            let mut expired = row.account.sign_in.clone();
            expired.state = SignInState::Expired;
            store
                .save_account_sign_in(&mut row, expired, now())
                .unwrap();
            assert!(row.charges.codex_top_up.is_some());
            let mut returned = row.account.sign_in.clone();
            returned.state = SignInState::SignedIn;
            store
                .save_account_sign_in(&mut row, returned, now())
                .unwrap();
        }
        read(&mut owner, &account).await;
        let answer = listed(&mut owner, &account).await;
        assert_eq!(answer["overage"], "unknown", "{had_sign_in}: {answer}");
        assert_eq!(
            answer["extra_charges"]["ask_codex_top_up"], true,
            "{answer}"
        );
    }
}

struct OpenPeriodicGate(Arc<crate::pty::tests_hook::Gate>);

impl Drop for OpenPeriodicGate {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[derive(Clone, Copy)]
enum AgeCharge {
    BeforeRead,
    AfterRead,
    KeepFresh,
}

async fn periodic_read_at_stop(
    age: AgeCharge,
    reply: ClaudeReply,
    expected: crate::wire::accounts::AccountOverage,
) -> (Core, Arc<ClaudeProbe>, Client, String, Account, Value) {
    let core = core();
    let vendor = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    plan(&core, &project, &[(&account, None)], &[], false);
    read(&mut owner, &account).await;
    let gate = OpenPeriodicGate(core.service().pty.park_periodic_gate_read());
    let started = ok(&start(&mut owner, &project, "worker").await).clone();
    wait("the first Claude process", || {
        (vendor.launches.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    wait(
        "the periodic gate check to enter while the worker is running",
        || gate.0.parks_within(Duration::ZERO).then_some(()),
    )
    .await;
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    assert!(
        !store(&core)
            .lock()
            .unwrap()
            .has_live_claude_account(&account.id)
            .unwrap()
    );

    let asked_before = store(&core)
        .lock()
        .unwrap()
        .limits_asked_at(&account.id)
        .unwrap()
        .unwrap();
    wait("the periodic read's minimum interval to pass", || {
        (now() > asked_before + 1).then_some(())
    })
    .await;
    let reads = vendor.reads.load(Ordering::SeqCst);
    *vendor.reply.lock().unwrap() = reply;
    if matches!(age, AgeCharge::BeforeRead) {
        charges_are_old(&core, &account);
        assert_charges_are_old(&core, &account, "age before releasing the periodic check");
    }
    drop(gate);
    wait_for_account_gate(&core, &account).await;
    assert_eq!(
        vendor.reads.load(Ordering::SeqCst),
        reads + 1,
        "the periodic check sent one get_usage after the worker stopped"
    );

    let db = store(&core);
    let db = db.lock().unwrap();
    let row = db.account(&account.id).unwrap().unwrap();
    let asked = db.limits_asked_at(&account.id).unwrap().unwrap();
    drop(db);
    let read_age = now() - asked;
    assert!(
        asked > asked_before,
        "the periodic check did not store a newer quota question"
    );
    assert!((0..=core.service().accounts.limits.fresh_ms).contains(&read_age));
    assert_eq!(row.account.overage, expected);
    eprintln!(
        "periodic check stored {:?}: quota question age={read_age} ms, charge evidence={:?}, reads={}",
        row.account.overage,
        row.charges.evidence.program,
        vendor.reads.load(Ordering::SeqCst)
    );
    if matches!(age, AgeCharge::AfterRead) {
        charges_are_old(&core, &account);
    }
    (core, vendor, owner, project, account, started)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ageing_after_the_periodic_check_makes_the_press_ask() {
    assert!(claude_usage_is_supported());
    let (core, vendor, mut owner, project, account, started) = periodic_read_at_stop(
        AgeCharge::AfterRead,
        ClaudeReply::Enabled(json!(false)),
        crate::wire::accounts::AccountOverage::None,
    )
    .await;
    let release = Arc::new(AtomicBool::new(false));
    *vendor.reply.lock().unwrap() = ClaudeReply::Held {
        release: release.clone(),
        enabled: false,
    };
    let reads = vendor.reads.load(Ordering::SeqCst);
    let launches = vendor.launches.load(Ordering::SeqCst);
    let mut window = core.owner().await;
    assert_charges_are_old(&core, &account, "age after the periodic check");
    let mut press = tokio::spawn(async move { start(&mut window, &project, "worker").await });
    wait_for_refusal_question(
        &vendor,
        reads,
        launches,
        &mut press,
        "age after the periodic check",
    )
    .await;
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    release.store(true, Ordering::SeqCst);
    let answer = press.await.unwrap();
    assert_eq!(answer["error"]["code"], "interrupted", "{answer}");
    assert_eq!(vendor.reads.load(Ordering::SeqCst), reads + 1);
    assert_eq!(vendor.launches.load(Ordering::SeqCst), launches);
    eprintln!("age after the periodic check: asked once, interrupted, no launch");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ageing_before_the_periodic_check_fails_at_the_age_assertion() {
    assert!(claude_usage_is_supported());
    let (core, _vendor, _owner, _project, account, _started) = periodic_read_at_stop(
        AgeCharge::BeforeRead,
        ClaudeReply::Enabled(json!(false)),
        crate::wire::accounts::AccountOverage::None,
    )
    .await;
    assert_charges_are_old(&core, &account, "age before the periodic check");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_old_order_fails_the_wait_with_a_real_start_on_fresh_no_charges() {
    assert!(claude_usage_is_supported());
    let (core, vendor, mut owner, project, _account, started) = periodic_read_at_stop(
        AgeCharge::BeforeRead,
        ClaudeReply::Enabled(json!(false)),
        crate::wire::accounts::AccountOverage::None,
    )
    .await;
    let reads = vendor.reads.load(Ordering::SeqCst);
    let launches = vendor.launches.load(Ordering::SeqCst);
    let mut window = core.owner().await;
    let mut press = tokio::spawn(async move { start(&mut window, &project, "worker").await });
    wait("the press to answer", || press.is_finished().then_some(())).await;
    wait("the successor to start on fresh no-charge evidence", || {
        (vendor.launches.load(Ordering::SeqCst) == launches + 1).then_some(())
    })
    .await;
    assert_eq!(vendor.reads.load(Ordering::SeqCst), reads);
    // Stop the genuine successor before invoking the diagnostic that deliberately panics.
    let role = started["role"]["id"].clone();
    ok(&owner
        .mutation(
            "agent.stop",
            json!({"role_id":role, "expect_generation":2, "grace_ms":0}),
            Uuid::now_v7(),
        )
        .await);
    wait_for_refusal_question(
        &vendor,
        reads,
        launches,
        &mut press,
        "age before the periodic check",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_charges_on_answer_names_metered_without_starting_or_asking_again() {
    assert!(claude_usage_is_supported());
    let (_core, vendor, mut owner, project, account, _started) = periodic_read_at_stop(
        AgeCharge::KeepFresh,
        ClaudeReply::Enabled(json!(true)),
        crate::wire::accounts::AccountOverage::Possible,
    )
    .await;
    let reads = vendor.reads.load(Ordering::SeqCst);
    let answer = start(&mut owner, &project, "worker").await;
    let error = &answer["error"];
    let candidate = &error["details"]["candidates"][0];
    assert_eq!(error["code"], "no_account", "{answer}");
    assert_eq!(candidate["account_id"], account.id, "{answer}");
    assert_eq!(candidate["reasons"][0], "metered", "{answer}");
    assert_eq!(vendor.reads.load(Ordering::SeqCst), reads, "{answer}");
    assert_eq!(vendor.launches.load(Ordering::SeqCst), 1, "{answer}");
    eprintln!("fresh charges on: {answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_unknown_charge_answer_asks_without_starting_before_the_answer() {
    assert!(claude_usage_is_supported());
    let (core, vendor, mut owner, project, account, started) = periodic_read_at_stop(
        AgeCharge::KeepFresh,
        ClaudeReply::Missing,
        crate::wire::accounts::AccountOverage::Unknown,
    )
    .await;
    let release = Arc::new(AtomicBool::new(false));
    *vendor.reply.lock().unwrap() = ClaudeReply::Held {
        release: release.clone(),
        enabled: false,
    };
    let mut window = core.owner().await;
    let reads = vendor.reads.load(Ordering::SeqCst);
    let launches = vendor.launches.load(Ordering::SeqCst);
    let service = core.service();
    let row = store(&core)
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        row.account.overage,
        crate::wire::accounts::AccountOverage::Unknown
    );
    assert_eq!(
        service.start_verdict(&row),
        crate::wire::accounts::LimitVerdict::Room
    );
    let mut press = tokio::spawn(async move { start(&mut window, &project, "worker").await });
    wait_for_refusal_question(&vendor, reads, launches, &mut press, "fresh unknown").await;
    assert!(
        !press.is_finished(),
        "fresh unknown: press did not wait for the answer"
    );
    assert_eq!(vendor.launches.load(Ordering::SeqCst), launches);
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    release.store(true, Ordering::SeqCst);
    let answer = press.await.unwrap();
    assert_eq!(answer["error"]["code"], "interrupted", "{answer}");
    assert_eq!(vendor.reads.load(Ordering::SeqCst), reads + 1);
    assert_eq!(vendor.launches.load(Ordering::SeqCst), launches);
    eprintln!("fresh unknown: one question, no launch before the answer or after Stop");
}
