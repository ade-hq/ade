//! The agent's own model and effort when another account takes its work over (pick.md).
use std::collections::BTreeSet;

use super::*;

fn low_opus() -> Tuple {
    tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Medium))
}

fn low_sol() -> Tuple {
    tuple(AccountClient::Codex, SOL, Some(Effort::Medium))
}

/// The agent runs on this pair on the account and leaves it.
fn leaves(running: Tuple, own: Option<Tuple>, account: &str) -> Successor {
    let pairs = [Some(running.clone()), own.clone()];
    Successor {
        own: own.unwrap_or_else(|| running.clone()),
        prior: prior(running, 4, account),
        pairs: pairs.into_iter().flatten().collect(),
        table: true,
        client: None,
        fresh: BTreeSet::new(),
    }
}

struct Went {
    to: String,
    effort: Option<Effort>,
    session: Option<SessionUse>,
    own: Option<Tuple>,
    decision: Decision,
}

fn go(setup: &mut Setup, successor: Successor) -> Went {
    setup.request.purpose = Purpose::Move;
    setup.request.intent = Intent::Successor(successor.clone());
    let decision = setup.decide();
    let chosen = match &decision.outcome {
        Outcome::Selected(chosen) => Some(chosen),
        Outcome::Refused { .. } => None,
    };
    Went {
        to: outcome(&decision),
        effort: chosen.and_then(|chosen| chosen.launch_effort),
        session: session(&decision),
        own: chosen.and_then(|chosen| successor.given_up(chosen).cloned()),
        decision,
    }
}

fn implementation() -> Setup {
    Setup::new(Kind::Implementation)
}

fn has(went: &Went, model: &str, account: &str, reason: &str) -> bool {
    let blockers = blockers(&went.decision, model, account);
    blockers.iter().any(|blocker| blocker.reason == reason)
}

#[test]
fn the_agents_pair_goes_before_the_table_in_both_pools() {
    let mut setup = implementation();
    let went = go(&mut setup, leaves(low_opus(), None, CLAUDE_1));
    assert_eq!(went.to, "claude-opus-5-5 claude-2");
    assert_eq!(went.effort, Some(Effort::Medium));
    assert_eq!(went.session, Some(SessionUse::Move));
    assert_eq!(went.own, None);

    // Other models have room in the primary pool, and the overflow has the agent's own.
    let mut setup = implementation();
    setup.hold(&[CODEX_2]);
    setup.overflow(CODEX_3);
    let went = go(&mut setup, leaves(low_sol(), None, CODEX_1));
    assert_eq!(went.to, "gpt-6.2-sol codex-3");
    assert_eq!(went.effort, Some(Effort::Medium));

    // The primary pool goes first for the pair, and for the table after it.
    let mut setup = implementation();
    setup.overflow(CODEX_3);
    let went = go(&mut setup, leaves(low_sol(), None, CODEX_1));
    assert_eq!(went.to, SOL_2);
    assert!(has(&went, SOL, CODEX_3, "primary_available"));
    let mut setup = implementation();
    setup.hold(&[CLAUDE_2, CODEX_1, CODEX_2]);
    setup.overflow(CODEX_3);
    let went = go(&mut setup, leaves(low_opus(), None, CLAUDE_1));
    assert_eq!(went.to, NEON);
    assert_eq!(went.session, Some(SessionUse::New));
    assert_eq!(went.own, Some(low_opus()));
    assert_eq!(went.decision.candidates[0].tuple, low_opus());
}

#[test]
fn an_agent_on_another_model_keeps_it_first_and_then_gets_its_own_back() {
    let agent = || leaves(sol(), Some(low_opus()), CODEX_1);
    let went = go(&mut implementation(), agent());
    assert_eq!(went.to, SOL_2);
    assert_eq!(went.session, Some(SessionUse::Move));
    assert_eq!(went.own, Some(low_opus()));

    let mut setup = implementation();
    setup.hold(&[CODEX_2]);
    let went = go(&mut setup, agent());
    assert_eq!(went.to, "claude-opus-5-5 claude-1");
    assert_eq!(went.effort, Some(Effort::Medium));
    assert_eq!(went.session, Some(SessionUse::New));
    assert_eq!(went.own, None);
}

#[test]
fn the_ceiling_lowers_the_effort_and_the_tables_filters_do_not_apply() {
    let high = tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Xhigh));
    let mut setup = implementation();
    setup.policy["owner"]["effort_ceiling"] = json!("medium");
    let went = go(&mut setup, leaves(high.clone(), None, CLAUDE_1));
    assert_eq!(went.to, "claude-opus-5-5 claude-2");
    assert_eq!(went.effort, Some(Effort::Medium));
    assert_eq!(went.session, Some(SessionUse::Move));
    assert_eq!(went.own, Some(high));

    // The model has no level at the ceiling, so it runs at the next one below.
    for profile in setup.profiles(AccountClient::Codex) {
        profile.efforts = vec![Effort::Low, Effort::High];
    }
    let went = go(&mut setup, leaves(sol(), None, CODEX_1));
    assert_eq!((went.to.as_str(), went.effort), (SOL_2, Some(Effort::Low)));

    let mut agent = leaves(low_opus(), None, CLAUDE_1);
    agent.prior.risk = Risk::High;
    let went = go(&mut implementation(), agent);
    assert_eq!(went.to, "claude-opus-5-5 claude-2");
    assert_eq!(went.effort, Some(Effort::Medium));

    // Nobody knows the effort: the core pins it as for the table, and nothing was given up.
    let unknown = tuple(AccountClient::ClaudeCode, OPUS, None);
    let went = go(&mut implementation(), leaves(unknown, None, CLAUDE_1));
    assert_eq!(went.effort, Some(Effort::Medium));
    assert_eq!(went.own, None);
}

#[test]
fn a_forbidden_or_paused_model_goes_on_in_its_session_alone() {
    for (model, reason) in [(FABLE, "fable_not_allowed"), (OPUS, "model_paused")] {
        let pair = tuple(AccountClient::ClaudeCode, model, Some(Effort::Medium));
        let mut setup = implementation();
        if model == OPUS {
            setup.pause("claude_code", OPUS);
        }
        let went = go(&mut setup, leaves(pair.clone(), None, CLAUDE_1));
        assert_eq!(went.to, format!("{model} claude-2"));
        assert_eq!(went.session, Some(SessionUse::Move));

        let mut fresh = leaves(pair.clone(), None, CLAUDE_1);
        fresh.fresh.insert(CLAUDE_2.into());
        let mut unverified = leaves(pair.clone(), None, CLAUDE_1);
        unverified.prior.session_verified = false;
        for agent in [fresh, unverified] {
            let went = go(&mut setup, agent);
            assert_eq!(went.to, SOL_1, "{model}");
            assert!(has(&went, model, CLAUDE_2, reason), "{model}");
            assert_eq!(went.own, Some(pair.clone()));
        }
    }
}

/// Event: what is left in the plan charges for use, and the agent has a pair, one of its own and
/// the table to go by.
#[test]
fn an_account_that_can_charge_counts_in_no_step_and_no_pool() {
    let agent = || leaves(low_sol(), Some(low_opus()), CODEX_1);
    let mut setup = implementation();
    setup.overflow(CODEX_3);
    for account in [CODEX_2, CODEX_3, CLAUDE_1, CLAUDE_2] {
        setup.account(account).unavailable = Some("metered");
    }
    let went = go(&mut setup, agent());
    assert_eq!(went.to, NEON);
    for (model, account) in [(SOL, CODEX_2), (SOL, CODEX_3), (OPUS, CLAUDE_1)] {
        assert!(has(&went, model, account, "metered"), "{model} {account}");
    }
    setup.account(AGY_1).unavailable = Some("metered");
    assert_eq!(go(&mut setup, agent()).to, REFUSED);
}

#[test]
fn a_failback_has_no_third_model() {
    let mut agent = leaves(low_opus(), None, CLAUDE_2);
    agent.table = false;
    let mut setup = implementation();
    let went = go(&mut setup, agent.clone());
    assert_eq!(went.to, "claude-opus-5-5 claude-1");
    assert_eq!(went.session, Some(SessionUse::Move));
    // The account it runs on is a candidate too: the agent stays there.
    setup.hold(&[CLAUDE_1]);
    let went = go(&mut setup, agent.clone());
    assert_eq!(went.to, "claude-opus-5-5 claude-2");
    assert_eq!(went.session, Some(SessionUse::Resume));
    setup.hold(&[CLAUDE_2]);
    assert_eq!(go(&mut setup, agent).to, REFUSED);
}

/// Event: a person chose Claude Code for the agent, its accounts are used up at night, and Codex has
/// room.
#[test]
fn an_agent_whose_client_a_person_chose_takes_no_other() {
    let claude = |agent: Successor| Successor {
        client: Some(AccountClient::ClaudeCode),
        ..agent
    };
    let agent = || leaves(low_opus(), None, CLAUDE_1);
    let mut setup = implementation();
    let went = go(&mut setup, claude(agent()));
    assert_eq!(went.to, "claude-opus-5-5 claude-2");
    setup.hold(&[CLAUDE_2]);
    let went = go(&mut setup, claude(agent()));
    assert_eq!(went.to, REFUSED);
    assert!(!went.decision.candidates.is_empty());
    for item in &went.decision.candidates {
        assert_eq!(item.tuple.client, AccountClient::ClaudeCode, "{item:?}");
    }
    assert_eq!(go(&mut setup, agent()).to, SOL_1);

    // It works in Codex for a while, and only its own pair is one of Claude Code.
    let away = leaves(sol(), Some(low_opus()), CODEX_1);
    let went = go(&mut implementation(), claude(away));
    assert_eq!(went.to, "claude-opus-5-5 claude-1");

    // The plan has the client, and neither the agent nor the table has a model of it.
    let qwen = AccountClient::QwenCode;
    let mut setup = implementation();
    setup
        .snapshot
        .accounts
        .push(account(QWEN_1, qwen, Pool::Primary));
    let agent = Successor {
        client: Some(qwen),
        ..agent()
    };
    assert_eq!(go(&mut setup, agent).to, "refused client_not_in_table");
}
