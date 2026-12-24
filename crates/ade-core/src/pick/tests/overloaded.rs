//! A model whose provider had no capacity (pick.md, "An overloaded model").
use super::*;

const CLAUDE: AccountClient = AccountClient::ClaudeCode;

fn block(client: AccountClient, model: &str, effort: Option<Effort>, ago: i64) -> CapacityBlock {
    CapacityBlock {
        client,
        model: model.into(),
        effort,
        at: NOW - ago,
    }
}

/// Sonnet, then Opus, for a start that ADE routes.
fn setup(blocks: Vec<CapacityBlock>) -> Setup {
    let mut setup = Setup::new(Kind::Implementation);
    let row = |model, tier| option("claude_code", model, tier, Some("high"));
    setup.table("implementation", json!([row(SONNET, 3), row(OPUS, 4)]));
    setup.snapshot.capacity_blocks = blocks;
    setup
}

fn until(ago: i64) -> Vec<Blocker> {
    vec![Blocker {
        reason: "capacity_block",
        lifts: Lifts::At(NOW - ago + 30 * MINUTE),
    }]
}

const SONNET_1: &str = "claude-sonnet-5-5 claude-1";
const OPUS_1: &str = "claude-opus-5-5 claude-1";

#[test]
fn a_new_session_takes_the_next_model_until_half_an_hour_after_the_last_refusal() {
    let sonnet = |ago| block(CLAUDE, SONNET, None, ago);
    for (blocks, to) in [
        (vec![], SONNET_1),
        (vec![sonnet(0)], OPUS_1),
        (vec![sonnet(29 * MINUTE)], OPUS_1),
        (vec![sonnet(30 * MINUTE)], SONNET_1),
        // The clock was ahead when this was written, and has been set back.
        (vec![sonnet(-1)], SONNET_1),
        (vec![sonnet(-1), sonnet(10 * MINUTE)], OPUS_1),
    ] {
        assert_eq!(outcome(&setup(blocks.clone()).decide()), to, "{blocks:?}");
    }

    // Two agents were refused, and the later end counts, on every account.
    let blocks = vec![sonnet(10 * MINUTE), sonnet(20 * MINUTE)];
    let decision = setup(blocks).decide();
    for account in [CLAUDE_1, CLAUDE_2] {
        assert_eq!(blockers(&decision, SONNET, account), until(10 * MINUTE));
    }

    // Nothing is left: the first of the ends is the time to try again.
    let blocks = vec![sonnet(5 * MINUTE), block(CLAUDE, OPUS, None, 12 * MINUTE)];
    let decision = setup(blocks).decide();
    assert_eq!(outcome(&decision), REFUSED);
    assert_eq!(retry_at(&decision), Some(NOW + 18 * MINUTE));
}

#[test]
fn codex_goes_to_a_lower_effort_and_then_to_another_model() {
    for (from, to) in [
        (
            Some(Effort::High),
            ("gpt-6.2-sol codex-1", Some(Effort::Medium)),
        ),
        (Some(Effort::Medium), (OPUS_1, Some(Effort::High))),
        (None, (OPUS_1, Some(Effort::High))),
    ] {
        let mut setup = setup(vec![block(AccountClient::Codex, SOL, from, MINUTE)]);
        let rows = json!([
            option("codex", SOL, 4, Some("high")),
            option("codex", SOL, 4, Some("medium")),
            option("claude_code", OPUS, 4, Some("high")),
        ]);
        setup.table("implementation", rows);
        let decision = setup.decide();
        let effort = match &decision.outcome {
            Outcome::Selected(chosen) => chosen.launch_effort,
            Outcome::Refused { .. } => None,
        };
        assert_eq!((outcome(&decision).as_str(), effort), to, "{from:?}");
    }
}

#[test]
fn the_name_in_the_record_meets_the_name_in_the_table() {
    for (table, record, blocked) in [
        ("opus", OPUS, true),
        ("opus[1m]", OPUS, true),
        ("claude-opus-5-5[1m]", OPUS, true),
        (OPUS, "claude-opus-5-5[1m]", true),
        ("opus", SONNET, false),
        (OPUS, "claude-opus-5-6", false),
    ] {
        let mut setup = setup(vec![block(CLAUDE, record, None, MINUTE)]);
        let own = |profile: &&Profile| profile.client == CLAUDE && profile.model == OPUS;
        let mut profile = (setup.snapshot.profiles.iter().find(own)).unwrap().clone();
        profile.model = table.into();
        setup.snapshot.profiles.push(profile);
        let rows = json!([option("claude_code", table, 4, Some("high"))]);
        setup.table("implementation", rows);
        let decision = setup.decide();
        let expected = if blocked { until(MINUTE) } else { vec![] };
        let found = blockers(&decision, table, CLAUDE_1);
        assert_eq!(found, expected, "{table} after {record}");
    }

    // Another client reaches the same model by a way of its own.
    let mut setup = setup(vec![block(CLAUDE, OPUS, None, MINUTE)]);
    setup.table(
        "implementation",
        json!([option("antigravity", HOSTED_OPUS, 4, None)]),
    );
    assert_eq!(outcome(&setup.decide()), "claude-opus-5-5-high agy-1");
}

#[test]
fn a_verified_session_goes_on_and_moves_with_its_model() {
    for (failure, to, used) in [
        (Failure::Review, OPUS_1, SessionUse::Resume),
        (Failure::Limit, "claude-opus-5-5 claude-2", SessionUse::Move),
    ] {
        let mut setup = setup(vec![block(CLAUDE, OPUS, None, MINUTE)]);
        setup.request.intent = Intent::Retry(prior(opus(), 4, CLAUDE_1), failure);
        let decision = setup.decide();
        assert_eq!(outcome(&decision), to);
        assert_eq!(session(&decision), Some(used));
    }
}

#[test]
fn a_caller_who_names_the_model_gets_it_and_an_override_does_not() {
    let named = |model: Option<&str>| {
        let mut setup = setup(vec![block(CLAUDE, SONNET, None, MINUTE)]);
        setup.request.intent = Intent::Named(Named {
            client: CLAUDE,
            client_chosen: false,
            model: model.map(str::to_owned),
            effort: Some(Effort::High),
            unbound_worker: true,
        });
        outcome(&setup.decide())
    };
    assert_eq!(named(Some(SONNET)), SONNET_1);
    // An effort names no model: the table still chooses it.
    assert_eq!(named(None), OPUS_1);

    let mut setup = setup(vec![block(CLAUDE, SONNET, None, MINUTE)]);
    setup.request.intent = Intent::Override {
        tuple: tuple(CLAUDE, SONNET, Some(Effort::High)),
        account_id: None,
        exception: None,
    };
    let decision = setup.decide();
    assert_eq!(outcome(&decision), REFUSED);
    assert_eq!(blockers(&decision, SONNET, CLAUDE_1), until(MINUTE));
}

/// The lead's word blocks a Claude model at every effort, as its record would.
#[test]
fn a_leads_capacity_failure_takes_the_model_out_for_its_own_request() {
    let mut setup = setup(vec![]);
    let row = |model, tier, effort| option("claude_code", model, tier, Some(effort));
    let rows = json!([
        row(SONNET, 3, "high"),
        row(SONNET, 3, "low"),
        row(OPUS, 4, "high")
    ]);
    setup.table("implementation", rows);
    let failed = prior(tuple(CLAUDE, SONNET, Some(Effort::High)), 3, CLAUDE_1);
    let failure = Failure::Capacity {
        at: NOW - 10 * MINUTE,
    };
    setup.request.intent = Intent::Retry(failed, failure);
    let decision = setup.decide();
    assert_eq!(outcome(&decision), OPUS_1);
    for row in (decision.candidates.iter()).filter(|row| row.tuple.model == SONNET) {
        assert_eq!(row.blockers, until(10 * MINUTE), "{row:?}");
    }
}

#[test]
fn a_held_account_with_an_overloaded_model_is_held_first_and_waits_for_both() {
    let mut setup = setup(vec![
        block(CLAUDE, SONNET, None, MINUTE),
        block(CLAUDE, OPUS, None, MINUTE),
    ]);
    setup.hold(&[CLAUDE_1, CLAUDE_2]);
    let decision = setup.decide();
    let both = ["account_held", "capacity_block"];
    assert_eq!(reasons(&decision, SONNET, CLAUDE_1), both);
    assert_eq!(retry_at(&decision), Some(NOW + HOUR));
}
