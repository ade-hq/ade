//! A preview names a charge check only when it can make the account usable.
use super::*;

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

    for method in ["oauth_token", "api_key"] {
        *vendor.method.lock().unwrap() = Some(method);
        let checked = owner.req("account.check_sign_in", check_args.clone()).await;
        assert_eq!(ok(&checked)["account"]["sign_in"]["method"], method);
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
    let response = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "client":"claude_code", "model":"claude-sonnet-5-5",
                "account_id":pair.first.id, "role":{"key":"history","title":"History"},
                "cwd":{"kind":"project"}, "control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&response);
    let launch = last_launch(&core);
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };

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
        "{response}"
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
        "{response}"
    );
    assert_eq!(requests.load(Ordering::SeqCst), before);
}
