//! What is stored of a sign-in and what adehq remembers of the client's last word can disagree. The
//! newer of the two counts, and of two answers of the same moment the stricter one
//! (docs/contracts/accounts.md 1.5, rule 9).
use super::*;

/// Rewrites the stored answer, which was given `later` than the one that is remembered.
fn stores(core: &Core, account: &Account, method: &str, later: i64) {
    let handle = store(core);
    let _held = handle.lock().unwrap();
    let at = "SELECT json_extract(sign_in, '$.checked_at') FROM accounts WHERE id = ?1";
    let at: String = (core.db())
        .query_row(at, [&account.id], |row| row.get(0))
        .unwrap();
    let at = timestamp(parse_limit_timestamp(&at).unwrap() + later);
    let told = "UPDATE accounts SET sign_in =
        json_set(sign_in, '$.method', ?2, '$.checked_at', ?3) WHERE id = ?1";
    let changed = core.db().execute(told, params![account.id, method, at]);
    assert_eq!(changed.unwrap(), 1);
}

/// Events: the client has named one sign-in, and what is stored names another one, of a minute later,
/// of the same moment, or of a minute before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_newer_answer_counts_and_at_the_same_time_the_stricter_one() {
    let plan = "claude.ai";
    let mut came = Vec::new();
    let mut expected = Vec::new();
    for (remembered, stored, by_time) in [
        (plan, "oauth_token", [Some("way"), Some("way"), None]),
        // An account that is stored with a key refuses the plan until a check stores another sign-in.
        (plan, "api_key", [Some("key"), Some("key"), Some("key")]),
        ("oauth_token", plan, [None, Some("way"), Some("way")]),
        ("api_key", plan, [None, Some("key"), Some("key")]),
    ] {
        for (later, payer) in [MINUTE, 0, -MINUTE].into_iter().zip(by_time) {
            let mut case = Case::new(AccountClient::ClaudeCode).await;
            *case.answer.lock().unwrap() = Some(remembered);
            let check = json!({"account_id": case.own.id});
            let checked = case.owner.req("account.check_sign_in", check).await;
            let told = &ok(&checked)["account"]["sign_in"]["method"];
            assert_eq!(told, remembered, "{checked}");
            stores(&case.core, &case.own, stored, later);
            let named = case
                .asks(|service, row, cwd, billing| {
                    service.paid_elsewhere(row, None, cwd, billing.env)
                })
                .await;
            let named = json!(named)["kind"].as_str().map(str::to_owned);
            came.push((remembered, stored, later, named));
            expected.push((remembered, stored, later, payer.map(str::to_owned)));
        }
    }
    // Every row is told, so that none hides another.
    assert_eq!(
        came, expected,
        "remembered, stored, how much later, who pays"
    );
}

/// Event: the client has named a key, and a later check gets only numbers. They show a plan and not
/// who is signed in, so the key still counts, whatever of it is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn later_numbers_take_back_no_key_that_the_client_has_named() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    *case.answer.lock().unwrap() = Some("api_key");
    let check = json!({"account_id": case.own.id});
    let checked = case.owner.req("account.check_sign_in", check).await;
    assert_eq!(ok(&checked)["account"]["sign_in"]["method"], "api_key");
    let by_numbers = case
        .asks(|service, row, _, _| service.accounts.proofs.by_numbers(row, now() + MINUTE))
        .await;
    {
        let handle = store(&case.core);
        let _held = handle.lock().unwrap();
        let told = "UPDATE accounts SET sign_in = ?2 WHERE id = ?1";
        let stored = json!(by_numbers).to_string();
        let changed = case.core.db().execute(told, params![case.own.id, stored]);
        assert_eq!(changed.unwrap(), 1);
    }
    let named = case
        .asks(|service, row, cwd, billing| service.paid_elsewhere(row, None, cwd, billing.env))
        .await;
    assert_eq!(json!(named)["kind"], "key", "after the numbers: {named:?}");
}
