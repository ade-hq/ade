//! The client names a token that no settings name. It gives the same name to a sign-in that is
//! billed by use, so nobody can say who pays, and nothing starts there by itself
//! (docs/contracts/accounts.md 1.4).
use super::*;

/// Event: a lead works on such an account, whose numbers show room, and starts another agent
/// without naming one. Nobody starts and no person is asked. Once the settings name the token, the
/// same start goes there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_nobody_on_a_token_that_no_settings_name() {
    // The core has heard of the token before, or only the client knows of it.
    for stored in [true, false] {
        let (mut case, mut lead) = a_lead_on_its_own_account().await;
        case.since_the_reading(&case.own, Now::Token);
        if stored {
            stands(&case.core, &case.own, TOKEN);
        }
        let answer = starts_another(&mut lead, &case.project).await;
        println!("stored {stored}, in no settings: {answer}");
        assert_eq!(answer["error"]["code"], "no_account", "{answer}");
        case.nobody_launched();
        let list = case.owner.req("control.approval.list", json!({})).await;
        assert_eq!(ok(&list)["approvals"], json!([]), "stored {stored}");

        Names::Token.written(&case.core, &case.own);
        let answer = starts_another(&mut lead, &case.project).await;
        println!("stored {stored}, in the settings: {answer}");
        assert_account(ok(&answer), &case.own);
        assert_home(&case.launched(), &case.own);
    }
}

/// Event: the core has heard of the token before, no settings name it, and the client gives no
/// answer. Nobody starts and no person is asked. The answer to the lead says of the account itself
/// that its subscription is not confirmed, and that a person can start there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_client_leaves_the_reason_of_the_account_where_no_settings_name_the_token() {
    let (mut case, mut lead) = a_lead_on_its_own_account().await;
    case.since_the_reading(&case.own, Now::Silent);
    stands(&case.core, &case.own, TOKEN);
    let answer = starts_another(&mut lead, &case.project).await;
    println!("a silent client, in no settings: {answer}");
    assert_eq!(answer["error"]["code"], "no_account", "{answer}");
    says_unverified(&answer, &case.own);
    assert_eq!(answer["error"]["details"]["by_hand"], case.own.id);
    let told = answer["error"]["message"].as_str().unwrap();
    assert!(told.contains("A person can start an agent on"), "{told}");
    case.nobody_launched();
    let list = case.owner.req("control.approval.list", json!({})).await;
    assert_eq!(ok(&list)["approvals"], json!([]));
}

/// Event: a lead names such an account for a new agent. The person is asked, and reads that nobody
/// knows who pays, not that a key does. The person's own start there asks nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_that_names_an_account_by_a_token_that_no_settings_name_asks_the_person() {
    let road = Road::NamedForANewAgent;
    let (mut case, mut lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Token).await;
    let answer = asks_for(&case, &mut lead, &role, road).await;
    println!("the lead: {answer}");
    assert_eq!(reasons(&answer), json!(["payer_unknown"]), "{answer}");
    case.nobody_launched();
    let list = case.owner.req("control.approval.list", json!({})).await;
    let cards = ok(&list)["approvals"].as_array().unwrap().clone();
    let [card] = cards.as_slice() else {
        panic!("one request: {cards:?}");
    };
    let named = &card["subject"]["terms"]["paid_elsewhere"];
    assert_eq!(*named, json!({"kind": "way"}), "{card}");

    let mut person = case.core.owner().await;
    let answer = asks_for(&case, &mut person, &role, road).await;
    println!("the person: {answer}");
    assert_account(ok(&answer), road.account(&case));
    case.launched();
}

/// Event: the core has heard of the token before, and the person has signed in with their plan
/// since, outside adehq. A lead names the account. The client names the plan when it is asked, so
/// what is stored asks nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_token_asks_nobody_once_the_client_names_the_plan() {
    let road = Road::NamedForANewAgent;
    let (mut case, mut lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Plan).await;
    stands(&case.core, road.account(&case), TOKEN);
    let answer = asks_for(&case, &mut lead, &role, road).await;
    println!("the plan again: {answer}");
    assert_account(ok(&answer), road.account(&case));
    case.launched();
    let list = case.owner.req("control.approval.list", json!({})).await;
    assert_eq!(ok(&list)["approvals"], json!([]));
}
