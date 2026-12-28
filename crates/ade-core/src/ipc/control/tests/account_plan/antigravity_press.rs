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

    // This is the original window's request. It can identify the account, but cannot send the
    // terms yet. Once the extension exists, send the terms captured above in the same request.
    let request = json!({
        "project_id": project,
        "client": "antigravity",
        "role": {"key":"worker", "title":"Worker"},
        "cwd": {"kind":"project"},
        "control": {"set":"worker"},
        "account_id": account.id,
        "expect_account_id": shown["id"],
    });
    let reply = owner.mutation("agent.start", request, Uuid::now_v7()).await;
    assert_eq!(
        reply["ok"], false,
        "the changed terms need a new confirmation before launching: {reply}"
    );
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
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
    assert!(launches.try_recv().is_err(), "the vendor launched: {reply}");
}
