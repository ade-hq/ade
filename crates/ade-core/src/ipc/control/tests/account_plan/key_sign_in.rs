//! An account that is kept as a subscription without extra charges while its client is signed in
//! with a key, so every use is paid (accounts.md 1.4). No case has a key: the client's answer
//! names the way of the sign-in and nothing else.
use super::{choice::Working, *};

/// What the last check of the sign-in stored.
fn signed_in_by(core: &Core, account: &Account, method: &str) {
    let changed = core.db().execute(
        "UPDATE accounts SET sign_in = json_set(sign_in, '$.method', ?1) WHERE id = ?2",
        params![method, account.id],
    );
    assert_eq!(changed.unwrap(), 1);
}

/// Event: the person signs the client in with a key in the folder of an account that they once
/// marked as free of extra charges, and an agent there is told to go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_continues_no_session_on_an_account_known_to_be_signed_in_with_a_key() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let first = &pair.first;
    plan(&core, &pair.project, &[(first, None)], &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, first).await;
    signed_in_by(&core, first, "api_key");

    let refused = role
        .relaunch(&mut owner, 1, json!({"session":"resume"}))
        .await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    role.assert_untouched(&core, 1);

    // A start that names the account is the person's own choice.
    let named = json!({"session":"resume", "account_id":first.id});
    let response = role.relaunch(&mut owner, 1, named).await;
    assert_account(ok(&response), first);
    assert_resume(&last_launch(&core), first, &role.launch);
}
