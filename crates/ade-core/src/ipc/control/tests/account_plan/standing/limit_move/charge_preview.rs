//! A preview names a charge check only when it can make the account usable.
use super::*;
use crate::agents::claude::carry::{self, CarryError};

async fn set_overage(owner: &mut Client, account: &Account, overage: &str) {
    let updated = owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":overage}),
        )
        .await;
    ok(&updated);
}

fn move_query(pair: &Pair, role: &Role) -> Value {
    json!({"project_id":pair.project, "role_id":role.id})
}

fn check_for(account: &Account) -> Value {
    json!({"account_id":account.id, "remaining_percent":90.0})
}

fn assert_no_charge_offer(response: &Value, account: &Account) {
    let answer = ok(response);
    assert!(
        answer.get("charge_check").is_none(),
        "charge offer has another blocker: {response}"
    );
    let row = answer["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["account_id"] == account.id)
        .expect("the spare is still considered");
    assert!(
        row.get("remaining_percent").is_none(),
        "charge offer has another blocker: {response}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_1021_live_payer_proof_excludes_the_spare_from_charge_notices() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = worker(&core, &mut owner, &pair, "payer-preview").await;
    let spare = &pair.second;
    let query = move_query(&pair, &role);
    let mut preview = directory_test_picker(&core).await;
    let check_args = json!({"account_id":spare.id});
    let stored_plan: String = core
        .db()
        .query_row(
            "SELECT sign_in FROM accounts WHERE id = ?1",
            [&spare.id],
            |row| row.get(0),
        )
        .unwrap();
    set_overage(&mut owner, spare, "unknown").await;
    spare.reading(&core, 10, in_an_hour());
    let before = preview.req("account.plan.preview", query.clone()).await;
    assert_eq!(ok(&before)["charge_check"], check_for(spare), "{before}");

    vendor.says(10, in_an_hour());
    for method in ["oauth_token", "api_key"] {
        *vendor.method.lock().unwrap() = Some(method);
        let status_calls = vendor.status_after.lock().unwrap().len();
        let checked = owner.req("account.check_sign_in", check_args.clone()).await;
        assert!(
            vendor.status_after.lock().unwrap().len() > status_calls,
            "the sign-in check must ask the fake for {method}"
        );
        assert_eq!(
            ok(&checked)["account"]["sign_in"]["method"],
            method,
            "{checked}"
        );
        // A preview can have a stored subscription sign-in beside a newer live proof.
        under_lock(&core, || {
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE accounts SET sign_in = ?1 WHERE id = ?2",
                        params![stored_plan, spare.id],
                    )
                    .unwrap(),
                1
            );
            spare.reading(&core, 10, in_an_hour());
        });
        for overage in ["unknown", "possible"] {
            set_overage(&mut owner, spare, overage).await;
            let response = preview.req("account.plan.preview", query.clone()).await;
            assert_no_charge_offer(&response, spare);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_1021_a_conflicting_transcript_blocks_the_charge_only_move_notice() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = worker(&core, &mut owner, &pair, "history").await;
    let saved = store(&core)
        .lock()
        .unwrap()
        .role(role.id.as_str().unwrap())
        .unwrap()
        .unwrap();
    // With no saved model, the picker uses its start table and labels the
    // candidate New. The actual move still tries this same-client session.
    assert!(saved.model.is_none(), "the role has no saved model");
    assert!(saved.session.is_some_and(|session| session.resumable));

    let spare = &pair.second;
    set_overage(&mut owner, spare, "unknown").await;
    spare.reading(&core, 10, in_an_hour());
    let mut preview = directory_test_picker(&core).await;
    let query = move_query(&pair, &role);
    let before = preview.req("account.plan.preview", query.clone()).await;
    assert_eq!(ok(&before)["charge_check"], check_for(spare), "{before}");

    let source = transcript(&role.launch);
    let path = spare
        .home
        .join(source.strip_prefix(&pair.first.home).unwrap());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = fs::read_to_string(source).unwrap();
    let divergent = original.replace("Fix the project build", "Check the settings");
    assert_ne!(divergent, original);
    fs::write(path, divergent).unwrap();
    assert!(matches!(
        carry::route(&pair.first.home, &spare.home, &role.launch.session),
        Err(CarryError::Conflict)
    ));

    for overage in ["unknown", "possible"] {
        set_overage(&mut owner, spare, overage).await;
        let response = preview.req("account.plan.preview", query.clone()).await;
        assert_no_charge_offer(&response, spare);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_1021_the_preview_passes_an_unmeasured_spare_to_find_a_measured_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = worker(&core, &mut owner, &pair, "spare-preview").await;
    let earlier = Account::register(
        &core,
        &mut owner,
        "earlier",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    set_overage(&mut owner, &earlier, "unknown").await;
    set_overage(&mut owner, &pair.second, "unknown").await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&earlier, None), (&pair.second, None)],
        &[],
        true,
    );
    let reset = in_an_hour();
    earlier.reading_at(&core, 10, reset, now() - 20 * MINUTE);
    pair.second.reading(&core, 10, reset);
    let mut preview = directory_test_picker(&core).await;
    let response = preview
        .req("account.plan.preview", move_query(&pair, &role))
        .await;
    let answer = ok(&response);
    let skipped = answer["skipped"].as_array().unwrap();
    let rank = |account: &Account| {
        skipped
            .iter()
            .position(|row| row["account_id"] == account.id)
            .unwrap()
    };
    assert!(rank(&earlier) < rank(&pair.second), "{response}");
    assert_eq!(
        answer["charge_check"],
        check_for(&pair.second),
        "the measured spare beyond the old reading: {response}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ade_1021_a_fresh_zero_credit_read_offers_the_pending_top_up_check() {
    use crate::ipc::control::tests::account_plan::extra_usage::codex_probe;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let requests = codex_probe(
        &core,
        json!({"hasCredits":false, "balance":"0", "unlimited":false}),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::register(&core, &mut owner, "spare", AccountClient::Codex, false).await;
    account.catalogue(&["gpt-6.2-sol"]);
    set_overage(&mut owner, &account, "unknown").await;
    ok(&owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await);
    let listed = owner.req("account.list", json!({})).await;
    let row = ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .unwrap();
    assert_eq!(row["extra_charges"]["ask_codex_top_up"], true);
    account.reading(&core, 10, in_an_hour());
    plan(&core, &project, &[(&account, None)], &[], false);
    let mut preview = directory_test_picker(&core).await;
    let before = requests.load(Ordering::SeqCst);
    assert!(before > 0);
    let response = preview
        .req(
            "account.plan.preview",
            json!({"project_id":project, "target":"new_agent", "client":"codex"}),
        )
        .await;
    let answer = ok(&response);
    assert!(answer["next"].is_null(), "{response}");
    assert_eq!(
        answer["charge_check"]["account_id"], account.id,
        "fresh zero credits need the top-up answer: {response}"
    );
    assert_eq!(requests.load(Ordering::SeqCst), before);
}
