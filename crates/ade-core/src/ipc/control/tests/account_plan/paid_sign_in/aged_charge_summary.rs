use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::{codex_probe, notices};

const SIX_MINUTES: i64 = 6 * 60_000;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_counts_an_old_no_until_a_check_fails_but_still_asks_before_starting() {
    let mut case = Case::configured(AccountClient::Codex, "reading_min_interval_ms = 1\n").await;
    let mut caller = case.lead().await;
    let account = &case.other;
    let core = &case.core;
    let owner = &mut case.owner;
    let zero = json!({"hasCredits":false, "balance":"0", "unlimited":false});
    let requests = codex_probe(core, zero.clone());
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"unknown","codex_top_up":"off"}),
        )
        .await);
    plan(core, &case.project, &[(account, None)], &[], false);
    let mut window = directory_test_picker(core).await;
    let preview = json!({"project_id":case.project, "target":"automatic_accounts"});
    let args = json!({"account_id":account.id});
    let age = || {
        let handle = store(core);
        let _held = handle.lock().unwrap();
        let at = now() - SIX_MINUTES;
        let db = core.db();
        let changed = db.execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(
                 extra_charge_evidence, '$.program.at', ?1
             ) WHERE id = ?2",
            params![at, account.id],
        );
        assert_eq!(changed.unwrap(), 1);
        let changed = db.execute(
            "UPDATE account_readings SET reading = json_set(reading, '$.read_at', ?1, '$.asked_at', ?2),
                 read_at = ?2 WHERE account_id = ?3",
            params![timestamp(at), at, account.id],
        );
        assert_eq!(changed.unwrap(), 1);
    };
    ok(&owner.req("account.read_limits", args.clone()).await);
    assert!(requests.load(Ordering::SeqCst) > 0);
    let response = window.req("account.plan.preview", preview.clone()).await;
    let row = &ok(&response)["automatic_accounts"][0];
    assert_eq!(row["account_id"], account.id, "{row}");
    assert!(row["reason"].is_null(), "a fresh no must count: {row}");

    age();
    let before = requests.load(Ordering::SeqCst);
    let response = window.req("account.plan.preview", preview.clone()).await;
    let row = &ok(&response)["automatic_accounts"][0];
    assert_eq!(row["account_id"], account.id, "{row}");
    assert!(
        row["reason"].is_null(),
        "the summary must count the old no: {row}"
    );
    assert!(row["charge_note"].is_null(), "{row}");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        before,
        "the summary is read only"
    );

    {
        let handle = store(core);
        let _held = handle.lock().unwrap();
        account.reading_at(core, 100, now() + HOUR, now() - 60_000);
    }
    let response = window.req("account.plan.preview", preview.clone()).await;
    let row = &ok(&response)["automatic_accounts"][0];
    assert!(
        !row["reason"].is_null(),
        "a full window must still exclude the account: {row}"
    );
    assert_eq!(requests.load(Ordering::SeqCst), before);

    let failed = codex_probe(core, Value::Null);
    ok(&owner.req("account.read_limits", args.clone()).await);
    assert_eq!(failed.load(Ordering::SeqCst), 1);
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
    assert_eq!(row["reason"], "metered", "{row}");
    assert_eq!(row["charge_note"], "unchecked", "{row}");

    age();
    let requests = codex_probe(core, zero);
    ok(&owner.req("account.read_limits", args).await);
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    age();
    let response = window.req("account.plan.preview", preview).await;
    assert!(ok(&response)["automatic_accounts"][0]["reason"].is_null());
    let requests = codex_probe(
        core,
        json!({"hasCredits":true, "balance":"14", "unlimited":false}),
    );
    let response = caller
        .mutation(
            "agent.start",
            json!({
                "project_id":case.project, "client":"codex", "model":SOL,
                "role":{"key":"fresh-worker","title":"Worker"},
                "cwd":{"kind":"project"}, "control":{"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(requests.load(Ordering::SeqCst), 1, "{response}");
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert_eq!(notices(core, account), 1);
    case.nobody_launched();
}

async fn automatic_refusal(window: &mut Client, case: &Case) -> Value {
    let response = window
        .req(
            "account.plan.preview",
            json!({"project_id":case.project,"target":"automatic_accounts"}),
        )
        .await;
    let row = &ok(&response)["automatic_accounts"][0];
    assert_eq!(row["account_id"], case.own.id, "{row}");
    row["reason"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_key_stays_billing_unverified_when_the_charge_answer_ages() {
    use crate::ipc::control::tests::account_plan::extra_usage::store_program_no;

    let case = Case::new(AccountClient::ClaudeCode).await;
    let project_settings = case.core.root.path().join("team/.claude");
    fs::create_dir_all(&project_settings).unwrap();
    fs::write(
        project_settings.join("settings.json"),
        json!({"env":{"ANTHROPIC_API_KEY":"fixture"}}).to_string(),
    )
    .unwrap();
    let mut window = directory_test_picker(&case.core).await;
    let reset = now() + HOUR;
    for age in [60_000, SIX_MINUTES] {
        let at = now() - age;
        store_program_no(&case.core, &case.own, at);
        case.own.reading_at(&case.core, 20, reset, at);
        assert_eq!(
            automatic_refusal(&mut window, &case).await,
            "billing_unverified",
            "the project's key must stay unverified at age {age}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unaskable_account_stays_out_when_the_charge_answer_ages() {
    use crate::ipc::control::tests::account_plan::extra_usage::store_program_no;

    let case = Case::new(AccountClient::ClaudeCode).await;
    fs::write(case.own.home.join("remote-settings.json"), "{}").unwrap();
    {
        let handle = store(&case.core);
        let _held = handle.lock().unwrap();
        case.core
            .db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&case.own.id],
            )
            .unwrap();
    }
    plan(
        &case.core,
        &case.project,
        &[(&case.own, Some(70))],
        &[],
        false,
    );
    let mut window = directory_test_picker(&case.core).await;
    store_program_no(&case.core, &case.own, now() - 60_000);
    let fresh = automatic_refusal(&mut window, &case).await;
    assert!(
        matches!(
            fresh.as_str(),
            Some("limits_unknown" | "share_unknown" | "vendor_limit_unknown")
        ),
        "an unread required limit must exclude the unaskable account: {fresh}"
    );
    store_program_no(&case.core, &case.own, now() - SIX_MINUTES);
    assert_eq!(
        automatic_refusal(&mut window, &case).await,
        fresh,
        "the unread limit still excludes the unaskable account"
    );
}
