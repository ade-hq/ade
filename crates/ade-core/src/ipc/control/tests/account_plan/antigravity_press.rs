//! A person's Antigravity launch cannot take costlier terms than the window showed.

use super::*;

enum Changed {
    GoogleCloud,
    ExtraCharges,
    Key,
}

async fn costlier_antigravity_terms(change: Changed) {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;
    let checked = owner
        .req("account.check_sign_in", json!({"account_id": account.id}))
        .await;
    let shown = &ok(&checked)["account"];
    assert_eq!(shown["id"], account.id);
    assert_eq!(shown["kind"], "subscription", "{shown}");
    assert_eq!(shown["overage"], "none", "{shown}");
    assert_ne!(shown["antigravity_google_cloud"], true, "{shown}");

    // The named account and confirmation were already on screen when these terms changed.
    match change {
        Changed::GoogleCloud => {
            let config = core.service().platform.paths.home().join(".gemini/config");
            fs::create_dir_all(&config).unwrap();
            fs::write(
                config.join("config.json"),
                r#"{"userSettings":{"enableAdc":true}}"#,
            )
            .unwrap();
        }
        Changed::ExtraCharges => {
            fs::write(
                account.home.join("settings.json"),
                r#"{"useG1Credits":true}"#,
            )
            .unwrap();
        }
        Changed::Key => {
            let update = owner
                .req(
                    "account.update",
                    json!({"account_id": account.id, "kind": "api_key"}),
                )
                .await;
            assert_eq!(ok(&update)["account"]["id"], account.id);
            assert_eq!(ok(&update)["account"]["kind"], "api_key");
        }
    }

    // Send the terms that were on screen before the edit, with the same account ID.
    let request = json!({
        "project_id": project,
        "client": "antigravity",
        "role": {"key":"worker", "title":"Worker"},
        "cwd": {"kind":"project"},
        "control": {"set":"worker"},
        "account_id": account.id,
        "expect_account_id": shown["id"],
        "payment_terms": shown["payment_terms"],
    });
    let reply = owner.mutation("agent.start", request, Uuid::now_v7()).await;
    assert_eq!(
        reply["ok"], false,
        "the changed terms need a new confirmation before launching: {reply}"
    );
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert_eq!(
        reply["error"]["details"]["reason"], "payment_terms_changed",
        "{reply}"
    );
    assert!(launches.try_recv().is_err(), "the vendor launched: {reply}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_antigravity_press_asks_again_when_google_cloud_was_enabled() {
    costlier_antigravity_terms(Changed::GoogleCloud).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_antigravity_press_asks_again_when_extra_credits_were_enabled() {
    costlier_antigravity_terms(Changed::ExtraCharges).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_antigravity_press_asks_again_when_the_subscription_became_a_key() {
    costlier_antigravity_terms(Changed::Key).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_without_an_account_or_terms_cannot_start_on_google_cloud() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;
    ok(&owner
        .req("account.check_sign_in", json!({"account_id": account.id}))
        .await);
    let config = core.service().platform.paths.home().join(".gemini/config");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.json"),
        r#"{"userSettings":{"enableAdc":true}}"#,
    )
    .unwrap();
    let resolved = owner
        .req(
            "account.resolve",
            json!({"project_id": project, "client": "antigravity"}),
        )
        .await;
    let resolution = ok(&resolved);
    assert_eq!(
        resolution["binding"]["account_id"], account.id,
        "{resolved}"
    );
    assert_eq!(
        resolution["account"]["antigravity_google_cloud"], true,
        "{resolved}"
    );

    // The old window or console can press without a resolved account and sends no payment terms.
    let request = json!({
        "project_id": project,
        "client": "antigravity",
        "role": {"key": "worker", "title": "Worker"},
        "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let reply = owner.mutation("agent.start", request, Uuid::now_v7()).await;
    assert_eq!(
        reply["ok"], false,
        "the account chosen by the core needs payment confirmation before launching: {reply}"
    );
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert_eq!(
        reply["error"]["details"]["reason"],
        "payment_terms_required"
    );
    assert_eq!(
        reply["error"]["message"],
        "This start may cost money. Confirm it in the adehq window."
    );
    assert!(launches.try_recv().is_err(), "the vendor launched: {reply}");
}

fn antigravity_press(project: &str, account: &Account) -> Value {
    json!({
        "project_id": project,
        "client": "antigravity",
        "role": {"key": "worker", "title": "Worker"},
        "cwd": {"kind": "project"},
        "control": {"set": "worker"},
        "account_id": account.id,
        "expect_account_id": account.id,
    })
}

async fn read_terms(owner: &mut Client, account: &Account) -> Value {
    let listed = owner.req("account.list", json!({})).await;
    ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .expect("the account is in the registry")["payment_terms"]
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_antigravity_press_starts_when_extra_charges_went_away() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;
    let file = account.home.join("settings.json");
    fs::write(&file, r#"{"useG1Credits":true}"#).unwrap();
    let mut request = antigravity_press(&project, &account);
    request["payment_terms"] = read_terms(&mut owner, &account).await;
    assert_eq!(request["payment_terms"]["extra_charges"], "possible");
    fs::write(&file, r#"{"useG1Credits":false}"#).unwrap();

    let reply = owner.mutation("agent.start", request, Uuid::now_v7()).await;
    assert_account(ok(&reply), &account);
    launches.recv_timeout(BOUND).expect("the vendor started");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_antigravity_press_can_confirm_unreadable_terms() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;
    let mut request = antigravity_press(&project, &account);
    request["payment_terms"] = read_terms(&mut owner, &account).await;
    assert_eq!(request["payment_terms"]["google_cloud"], "off");
    let config = core.service().platform.paths.home().join(".gemini/config");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.json"), "not JSON").unwrap();

    let reply = owner
        .mutation("agent.start", request.clone(), Uuid::now_v7())
        .await;
    let details = &reply["error"]["details"];
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert_eq!(details["reason"], "payment_terms_changed", "{reply}");
    assert_eq!(details["changed"], json!(["google_cloud"]), "{reply}");
    assert_eq!(
        details["payment_terms"]["google_cloud"], "unreadable",
        "{reply}"
    );
    assert!(launches.try_recv().is_err(), "the vendor launched: {reply}");

    // This is the next press of the same window with the returned warning.
    request["payment_terms"] = details["payment_terms"].clone();
    let accepted = owner.mutation("agent.start", request, Uuid::now_v7()).await;
    assert_account(ok(&accepted), &account);
    launches.recv_timeout(BOUND).expect("the vendor started");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_antigravity_press_can_start_with_free_terms() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;

    let reply = owner
        .mutation(
            "agent.start",
            antigravity_press(&project, &account),
            Uuid::now_v7(),
        )
        .await;
    assert_account(ok(&reply), &account);
    launches.recv_timeout(BOUND).expect("the vendor started");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unresolved_antigravity_press_can_confirm_the_resolved_google_cloud_terms() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;
    let config = core.service().platform.paths.home().join(".gemini/config");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.json"),
        r#"{"userSettings":{"enableAdc":true}}"#,
    )
    .unwrap();
    let mut request = json!({
        "project_id": project,
        "client": "antigravity",
        "role": {"key": "worker", "title": "Worker"},
        "cwd": {"kind": "project"},
        "control": {"set": "worker"},
        "payment_terms": {"payer": "unverified", "extra_charges": "unreadable"},
    });

    let reply = owner
        .mutation("agent.start", request.clone(), Uuid::now_v7())
        .await;
    let details = &reply["error"]["details"];
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert_eq!(details["reason"], "payment_terms_changed", "{reply}");
    assert_eq!(details["changed"], json!(["google_cloud"]), "{reply}");
    assert_eq!(details["payment_terms"]["account_id"], account.id);
    assert_eq!(details["payment_terms"]["google_cloud"], "on");
    assert!(launches.try_recv().is_err(), "the vendor launched: {reply}");

    request["payment_terms"] = details["payment_terms"].clone();
    request["expect_account_id"] = json!(account.id);
    let accepted = owner.mutation("agent.start", request, Uuid::now_v7()).await;
    assert_account(ok(&accepted), &account);
    launches.recv_timeout(BOUND).expect("the vendor started");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_press_checks_saved_extra_charges_for_claude_and_codex() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let _codex_launches = fake_codex(&core);
    let codex = Account::create_codex(&mut owner, "codex").await;
    for (key, account) in [("claude", claude), ("codex", codex)] {
        let shown = read_terms(&mut owner, &account).await;
        assert_eq!(shown["extra_charges"], "none", "{key}: {shown}");
        all_accounts::can_charge(&mut owner, &account).await;
        let request = json!({
            "project_id": project,
            "client": account.client,
            "role": {"key": key, "title": key},
            "cwd": {"kind": "project"},
            "control": {"set": "worker"},
            "account_id": account.id,
            "expect_account_id": account.id,
            "payment_terms": shown,
        });
        let reply = owner.mutation("agent.start", request, Uuid::now_v7()).await;
        let details = &reply["error"]["details"];
        assert_eq!(reply["ok"], false, "{key}: {reply}");
        assert_eq!(reply["error"]["admitted"], false, "{key}: {reply}");
        assert_eq!(details["reason"], "payment_terms_changed", "{key}: {reply}");
        assert_eq!(
            details["changed"],
            json!(["extra_charges"]),
            "{key}: {reply}"
        );
        assert_eq!(
            details["payment_terms"]["extra_charges"], "possible",
            "{key}: {reply}"
        );
    }
}
