//! A client that somebody chose for a start (pick.md, "A start on a chosen client").
use super::*;

const CLAUDE: AccountClient = AccountClient::ClaudeCode;
const SONNET_1: &str = "claude-sonnet-5-5 claude-1";

fn chosen(kind: Kind, client: AccountClient, effort: Option<Effort>) -> Setup {
    let mut setup = Setup::new(kind);
    setup.request.intent = Intent::Named(Named {
        client,
        client_chosen: true,
        model: None,
        effort,
        unbound_worker: true,
    });
    setup
}

fn assert_only(decision: &Decision, client: AccountClient) {
    assert!(!decision.candidates.is_empty());
    for item in &decision.candidates {
        assert_eq!(item.tuple.client, client, "{item:?}");
    }
}

#[test]
fn the_plan_picks_within_the_chosen_client() {
    // The table has Codex first, and a start without a choice takes it.
    assert_eq!(outcome(&Setup::new(Kind::Implementation).decide()), SOL_1);
    let decision = chosen(Kind::Implementation, CLAUDE, None).decide();
    assert_eq!(outcome(&decision), SONNET_1);
    assert_only(&decision, CLAUDE);

    let mut setup = chosen(Kind::Implementation, CLAUDE, Some(Effort::Low));
    setup.used(CLAUDE_1, 100.0, 10.0);
    let decision = setup.decide();
    assert_eq!(outcome(&decision), "claude-sonnet-5-5 claude-2");
    let Outcome::Selected(pick) = &decision.outcome else {
        unreachable!()
    };
    assert_eq!(pick.launch_effort, Some(Effort::Low));
    assert_only(&decision, CLAUDE);
}

#[test]
fn a_kind_without_the_client_goes_by_the_fallback_kind() {
    let codex = AccountClient::Codex;
    let decision = chosen(Kind::Standing, codex, None).decide();
    assert_eq!(outcome(&decision), SOL_1);
    assert_only(&decision, codex);
}

#[test]
fn a_chosen_client_without_room_is_refused_while_another_has_it() {
    let mut setup = chosen(Kind::Implementation, CLAUDE, None);
    for id in [CLAUDE_1, CLAUDE_2] {
        setup.used(id, 100.0, 10.0);
    }
    let decision = setup.decide();
    assert_eq!(outcome(&decision), REFUSED);
    assert_eq!(retry_at(&decision), Some(WEEK_RESET));
    assert_only(&decision, CLAUDE);
}

#[test]
fn a_client_that_the_plan_or_the_table_lacks_is_the_reason() {
    let qwen = AccountClient::QwenCode;
    let mut setup = chosen(Kind::Implementation, qwen, None);
    let decision = setup.decide();
    assert_eq!(outcome(&decision), "refused no_account_in_plan");
    assert_eq!(retry_at(&decision), None);

    let account = account(QWEN_1, qwen, Pool::Primary);
    setup.snapshot.accounts.push(account);
    let decision = setup.decide();
    assert_eq!(outcome(&decision), "refused client_not_in_table");
    assert_eq!(retry_at(&decision), None);

    // A named model needs no row of the table.
    if let Intent::Named(named) = &mut setup.request.intent {
        named.model = Some("qwen4-max".into());
    }
    assert_eq!(outcome(&setup.decide()), "qwen4-max qwen-1");
}
