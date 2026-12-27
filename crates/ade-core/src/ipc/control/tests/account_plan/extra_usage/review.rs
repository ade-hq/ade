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
