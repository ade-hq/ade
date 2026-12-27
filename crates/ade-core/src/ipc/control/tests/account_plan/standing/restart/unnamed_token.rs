//! After a reset, where the sign-in is a token that no settings name (docs/contracts/accounts.md
//! 1.4).
use super::*;

/// An agent in the dialogue at its limit, which adehq may send on after the reset.
async fn at_its_limit(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
) -> Option<(Arc<Dialogue>, Role)> {
    let dialogue = Dialogue::install(core).await?;
    let role = dialogue.limited(core, owner, pair).await;
    allow(owner, &role, "ade", &["reset"], 0).await;
    Some((dialogue, role))
}

/// The client of the first account is asked who is signed in, and this is what it says. Clients in
/// one folder run one after the other, so no answer of an earlier check comes after it.
async fn client_names(vendor: &Vendor, owner: &mut Client, pair: &Pair, method: &str) {
    vendor.says(2, now() + 300 * MINUTE);
    let check = json!({"account_id": pair.first.id});
    let checked = owner.req("account.check_sign_in", check).await;
    let told = &ok(&checked)["account"]["sign_in"];
    assert_eq!(told["method"], method, "{checked}");
}

/// The reset passes. adehq writes no line, and the row says that the payer is not known.
async fn gets_no_line(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
    role: &Role,
) {
    has_room_after(core, pair, role, now() - 30 * MINUTE).await;
    decided(core, role, &["account"]).await;
    let wait = waits_for(owner, pair, role, "limit_reset").await;
    two_looks(core).await;
    assert_eq!(reasons(core, role), ["account"]);
    assert_eq!(dialogue.told(), 0);
    assert_eq!(wait["paid_elsewhere"], json!({"kind": "way"}), "{wait}");
    assert_eq!(wait["obstacle"], Value::Null, "only a terminal has one");
}

/// Event: an agent stands in the dialogue at its limit, and its client names a token since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_no_line_to_a_dialogue_where_no_settings_name_the_token() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some((dialogue, role)) = at_its_limit(&core, &mut owner, &pair).await else {
        return;
    };
    *vendor.method.lock().unwrap() = Some("oauth_token");
    client_names(&vendor, &mut owner, &pair, "oauth_token").await;
    gets_no_line(&core, &mut owner, &pair, &dialogue, &role).await;
}

/// The same after adehq has been started again: a person's own start asks no client, so the stored
/// token is all that is known of the sign-in until the client is asked before the line.
fn only_the_token_is_known(core: &Core, pair: &Pair) {
    signed_in_with(core, &pair.first, "oauth_token");
    core.service().accounts.proofs.forget_names();
}

/// Event: the client is asked before the line, and it says a token too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_no_line_to_a_dialogue_whose_client_confirms_the_stored_token() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some((dialogue, role)) = at_its_limit(&core, &mut owner, &pair).await else {
        return;
    };
    only_the_token_is_known(&core, &pair);
    *vendor.method.lock().unwrap() = Some("oauth_token");
    gets_no_line(&core, &mut owner, &pair, &dialogue, &role).await;
}

/// Event: the same, and it says the plan: the person has signed in with it again outside adehq. The
/// line is written and arrives, and nobody has to press.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_the_line_to_a_dialogue_whose_client_says_the_plan_over_a_stored_token() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some((dialogue, role)) = at_its_limit(&core, &mut owner, &pair).await else {
        return;
    };
    only_the_token_is_known(&core, &pair);
    *vendor.method.lock().unwrap() = Some("claude.ai");
    let before = vendor.status_after.lock().unwrap().len();
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
    let asked = vendor.status_after.lock().unwrap().len() - before;
    assert_eq!(asked, 1, "the questions before the line");
}

/// Event: a token is stored, and the client has named the plan since. The plan pays, so the line is
/// written and arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_the_line_to_a_dialogue_whose_client_names_the_plan_beside_a_stored_token() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some((dialogue, role)) = at_its_limit(&core, &mut owner, &pair).await else {
        return;
    };
    client_names(&vendor, &mut owner, &pair, "claude.ai").await;
    signed_in_with(&core, &pair.first, "oauth_token");
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
}
