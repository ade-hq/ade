//! A client that the plan may not choose by itself (pick.md): ADE does not know its cost or what is
//! left. Each case has a table that names it before a subscription, and accounts of it with room, as
//! a person's own table can.
use std::collections::BTreeSet;

use super::*;

const OPEN: AccountClient = AccountClient::OpenCode2;
const CLAUDE: AccountClient = AccountClient::ClaudeCode;
const MODEL: &str = "standin/one";
const OPEN_1: &str = "0198c000-0000-7000-8000-0000000000f2";
const OPEN_2: &str = "0198c000-0000-7000-8000-0000000000f3";
const SONNET_1: &str = "claude-sonnet-5-5 claude-1";
const OPUS_1: &str = "claude-opus-5-5 claude-1";

fn setup() -> Setup {
    let mut setup = Setup::new(Kind::Implementation);
    let accounts = &mut setup.snapshot.accounts;
    // Before the subscriptions, so that neither the order of the plan nor the table's keeps it out.
    accounts.insert(0, account(OPEN_1, OPEN, Pool::Primary));
    accounts.insert(1, account(OPEN_2, OPEN, Pool::Primary));
    let like = |profile: &&Profile| profile.client == CLAUDE;
    let mut profile = (setup.snapshot.profiles.iter().find(like)).unwrap().clone();
    profile.client = OPEN;
    profile.model = MODEL.into();
    profile.moves_session = false;
    setup.snapshot.profiles.push(profile);
    let table = json!([
        option("open_code2", MODEL, 4, Some("high")),
        option("claude_code", SONNET, 4, Some("high")),
        option("open_code2", "standin/two", 4, Some("high")),
        option("claude_code", OPUS, 4, Some("high")),
    ]);
    setup.table("implementation", table);
    setup
}

fn open() -> Tuple {
    tuple(OPEN, MODEL, Some(Effort::High))
}

fn sonnet() -> Tuple {
    tuple(CLAUDE, SONNET, Some(Effort::High))
}

/// The work of an agent that ran on this pair and account goes on elsewhere.
fn leaves(pair: Tuple, account: &str, client: Option<AccountClient>) -> Successor {
    Successor {
        prior: prior(pair.clone(), 4, account),
        own: pair.clone(),
        pairs: vec![pair],
        table: true,
        client,
        fresh: BTreeSet::new(),
    }
}

fn named(client_chosen: bool, model: Option<&str>, effort: Option<Effort>) -> Intent {
    Intent::Named(Named {
        client: OPEN,
        client_chosen,
        model: model.map(str::to_owned),
        effort,
        unbound_worker: true,
    })
}

/// What the plan takes, once no OpenCode option was eligible, each for this reason.
fn passes_over(setup: &Setup) -> String {
    let decision = setup.decide();
    let mut weighed = 0;
    for item in &decision.candidates {
        if item.tuple.client == OPEN {
            weighed += 1;
            let said = |blocker: &Blocker| blocker.reason == "client_not_chosen";
            assert!(item.blockers.iter().any(said), "{item:?}");
        }
    }
    assert!(weighed > 0, "OpenCode was not weighed: {decision:?}");
    outcome(&decision)
}

/// Event: a form or a lead leaves everything to the plan, and the table has OpenCode first.
#[test]
fn a_start_by_the_plan_takes_the_next_option() {
    assert_eq!(passes_over(&setup()), SONNET_1);
    // The client that the caller only filled in, and an effort, which names no client.
    for effort in [None, Some(Effort::High)] {
        let mut setup = setup();
        setup.request.intent = named(false, None, effort);
        assert_eq!(passes_over(&setup), SONNET_1, "{effort:?}");
    }
}

/// Event: every subscription is used up at night, and OpenCode has room.
#[test]
fn work_that_leaves_its_account_waits_instead() {
    for purpose in [Purpose::Move, Purpose::Start] {
        // A move at a limit, and a recovery whose own account cannot take the session.
        let mut setup = setup();
        setup.request.purpose = purpose;
        setup.request.intent = Intent::Successor(leaves(sonnet(), CLAUDE_1, None));
        assert_eq!(passes_over(&setup), "claude-sonnet-5-5 claude-2");
        for id in [CLAUDE_1, CLAUDE_2] {
            setup.used(id, 100.0, 10.0);
        }
        assert_eq!(passes_over(&setup), REFUSED, "{purpose:?}");
    }
}

/// Event: a person gave the client back to the plan while the agent ran on OpenCode.
#[test]
fn an_agents_own_pair_is_no_choice_of_the_client() {
    let mut setup = setup();
    setup.request.intent = Intent::Successor(leaves(open(), OPEN_1, None));
    assert_eq!(passes_over(&setup), SONNET_1);
    // A return to the earlier account goes by the agent's own pairs alone.
    let mut back = leaves(open(), OPEN_1, None);
    back.table = false;
    setup.request.intent = Intent::Successor(back);
    assert_eq!(passes_over(&setup), REFUSED);
}

/// Event: Sonnet has no capacity, and the next row of the table is OpenCode's.
#[test]
fn an_overloaded_model_gives_way_to_the_next_subscription() {
    let mut setup = setup();
    setup.snapshot.capacity_blocks = vec![CapacityBlock {
        client: CLAUDE,
        model: SONNET.into(),
        effort: None,
        at: NOW - MINUTE,
    }];
    assert_eq!(passes_over(&setup), OPUS_1);
}

/// Event: OpenCode is all that a project's plan has.
#[test]
fn a_plan_with_no_other_account_starts_nothing_by_itself() {
    let mut setup = setup();
    (setup.snapshot.accounts).retain(|account| account.client == OPEN);
    let went = passes_over(&setup);
    assert!(went.starts_with("refused "), "{went}");
}

/// Event: somebody picks OpenCode for the agent, or a model of it, and it stays there.
#[test]
fn a_request_that_asks_for_the_client_gets_it() {
    let mut chosen = leaves(open(), OPEN_1, Some(OPEN));
    chosen.prior.session_verified = false;
    for (intent, used, to) in [
        (named(true, None, None), None, OPEN_1),
        (named(true, Some(MODEL), None), None, OPEN_1),
        (named(false, Some(MODEL), None), None, OPEN_1),
        // A restart of the agent that names a model.
        (Intent::Continue(prior(open(), 4, OPEN_1)), None, OPEN_1),
        (
            Intent::Override {
                tuple: open(),
                account_id: None,
                exception: None,
            },
            None,
            OPEN_1,
        ),
        // At a limit it goes to another account of the same client.
        (Intent::Successor(chosen), Some(OPEN_1), OPEN_2),
    ] {
        let mut setup = setup();
        setup.request.intent = intent.clone();
        if let Some(id) = used {
            setup.used(id, 100.0, 10.0);
        }
        let decision = setup.decide();
        if OPEN.definition().launch_available {
            assert_eq!(outcome(&decision), format!("{MODEL} {to}"), "{intent:?}");
        } else {
            let blocked = reasons(&decision, MODEL, to);
            assert_eq!(blocked, ["qualification_pending"], "{intent:?}");
        }
    }
}

#[test]
fn temporarily_unusable_subscriptions_do_not_make_open_code_sole() {
    for state in ["paused", "signed_out", "full"] {
        let mut setup = setup();
        for id in [CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1] {
            match state {
                "paused" => setup.hold(&[id]),
                "signed_out" => setup.account(id).unavailable = Some("sign_in_required"),
                "full" => setup.used(id, 100.0, 100.0),
                _ => unreachable!(),
            }
        }
        assert_eq!(passes_over(&setup), REFUSED, "{state}");
    }
}

/// A choice of program is not permission to move its running session onto another account.
#[test]
fn a_chosen_opencode_account_has_no_automatic_move_to_another_opencode_account() {
    let mut setup = setup();
    let mut leaving = leaves(open(), OPEN_1, Some(OPEN));
    leaving.prior.session_verified = false;
    setup.request.intent = Intent::Successor(leaving);
    setup.used(OPEN_1, 100.0, 10.0);
    let decision = setup.decide();
    assert!(
        !matches!(&decision.outcome, Outcome::Selected(row) if row.account_id == OPEN_2),
        "a different account is not a return: {decision:?}"
    );
}
