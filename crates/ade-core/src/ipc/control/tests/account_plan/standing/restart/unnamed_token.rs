//! After a reset, where the sign-in is a token that no settings name (docs/contracts/accounts.md
//! 1.4).
use super::*;

/// Event: an agent stands in the dialogue at its limit, and its client names a token since. The
/// reset passes. adehq writes no line, and the row says that the payer is not known.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_no_line_to_a_dialogue_where_no_settings_name_the_token() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let print = |when: &str| {
        let row = store(&core).lock().unwrap().account(&pair.first.id);
        core.service().print_payer(when, &row.unwrap().unwrap());
    };
    print("before the row is rewritten");
    signed_in_with(&core, &pair.first, "oauth_token");
    print("after the row is rewritten");
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    print("after the second look");
    decided(&core, &role, &["account"]).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    two_looks(&core).await;
    assert_eq!(reasons(&core, &role), ["account"]);
    assert_eq!(dialogue.told(), 0);
    assert_eq!(wait["paid_elsewhere"], json!({"kind": "way"}), "{wait}");
    assert_eq!(wait["obstacle"], Value::Null, "only a terminal has one");
}
