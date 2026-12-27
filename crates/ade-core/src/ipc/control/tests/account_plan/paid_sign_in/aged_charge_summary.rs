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
