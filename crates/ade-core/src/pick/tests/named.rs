//! What a start names: a model, an effort or both (pick.md, "A start that names a model").
use super::*;

fn setup(kind: Kind, client: AccountClient, model: Option<&str>, effort: Option<Effort>) -> Setup {
    let mut setup = Setup::new(kind);
    setup.request.intent = Intent::Named(Named {
        client,
        client_chosen: false,
        model: model.map(str::to_owned),
        effort,
        unbound_worker: true,
    });
    setup
}

fn opus_at(effort: Option<Effort>) -> Setup {
    setup(
        Kind::Implementation,
        AccountClient::ClaudeCode,
        Some(OPUS),
        effort,
    )
}

fn went(setup: &Setup) -> (String, Option<Effort>) {
    let decision = setup.decide();
    let effort = match &decision.outcome {
        Outcome::Selected(chosen) => chosen.launch_effort,
        Outcome::Refused { .. } => None,
    };
    (outcome(&decision), effort)
}

const OPUS_1: &str = "claude-opus-5-5 claude-1";

#[test]
fn the_table_gives_what_a_start_does_not_name() {
    // The table has Opus at high.
    for (named, runs) in [(None, Effort::High), (Some(Effort::Low), Effort::Low)] {
        assert_eq!(went(&opus_at(named)), (OPUS_1.into(), Some(runs)));
    }
    // A model that is in no table runs at the effort of an option without one.
    for (kind, runs) in [
        (Kind::Implementation, Effort::Medium),
        (Kind::Critical, Effort::High),
    ] {
        let qwen = "qwen4-max";
        let mut setup = setup(kind, AccountClient::QwenCode, Some(qwen), None);
        let account = account(QWEN_1, AccountClient::QwenCode, Pool::Primary);
        setup.snapshot.accounts.push(account);
        assert_eq!(went(&setup), ("qwen4-max qwen-1".into(), Some(runs)));
    }
    // The effort alone: the table's first model takes it, and one that cannot is passed over.
    let effort = Some(Effort::Low);
    let mut setup = setup(
        Kind::Implementation,
        AccountClient::ClaudeCode,
        None,
        effort,
    );
    assert_eq!(went(&setup), (SOL_1.into(), effort));
    setup.hold(&[CODEX_1, CODEX_2]);
    let (to, runs) = went(&setup);
    assert!(to.ends_with("claude-1"), "{to}");
    assert_eq!(runs, effort);
}

/// Event: a lead names a model that no table has, and the account offers it without the level that
/// the core pins.
#[test]
fn a_named_model_without_the_pinned_effort_takes_the_nearest_it_has() {
    use Effort::{High, Low, Medium, Xhigh};
    let refused = || (REFUSED.to_owned(), None);
    let runs = |effort| ("qwen4-max qwen-1".to_owned(), Some(effort));
    let on = |kind, levels: &[Effort], named, ceiling: Option<&str>| {
        let qwen = AccountClient::QwenCode;
        let mut setup = setup(kind, qwen, Some("qwen4-max"), named);
        let account = account(QWEN_1, qwen, Pool::Primary);
        setup.snapshot.accounts.push(account);
        setup
            .profiles(qwen)
            .for_each(|item| item.efforts = levels.to_vec());
        if let Some(ceiling) = ceiling {
            setup.policy["owner"]["effort_ceiling"] = json!(ceiling);
        }
        went(&setup)
    };
    let work = Kind::Implementation;
    // Medium is pinned: the next lower one, else the lowest above it.
    assert_eq!(on(work, &[Low, High], None, None), runs(Low));
    assert_eq!(on(work, &[High, Xhigh], None, None), runs(High));
    // Not above the owner's ceiling.
    assert_eq!(on(work, &[High], None, Some("medium")), refused());
    // High-risk work needs high, and the model has less.
    assert_eq!(on(Kind::Critical, &[Low, Medium], None, None), refused());
    // A named effort is refused, not changed.
    assert_eq!(on(work, &[High], Some(Medium), None), refused());
}

#[test]
fn only_the_named_model_is_weighed_in_both_pools() {
    // Other models have room in the primary pool.
    let mut setup = setup(
        Kind::Implementation,
        AccountClient::Codex,
        Some(SOL),
        Some(Effort::Medium),
    );
    setup.hold(&[CODEX_1, CODEX_2]);
    setup.overflow(CODEX_3);
    let decision = setup.decide();
    assert_eq!(outcome(&decision), "gpt-6.2-sol codex-3");
    assert!(
        decision
            .candidates
            .iter()
            .all(|item| { item.tuple.client == AccountClient::Codex && item.tuple.model == SOL })
    );
    setup.hold(&[CODEX_3]);
    assert_eq!(went(&setup).0, REFUSED);
}

#[test]
fn the_owners_rules_refuse_a_named_model() {
    let reason = |setup: &Setup, model| {
        let decision = setup.decide();
        assert_eq!(outcome(&decision), REFUSED);
        let blockers = blockers(&decision, model, CLAUDE_1);
        blockers.first().map(|blocker| blocker.reason)
    };
    let mut paused = opus_at(None);
    paused.pause("claude_code", OPUS);
    assert_eq!(reason(&paused, OPUS), Some("model_paused"));
    let mut ceiling = opus_at(Some(Effort::High));
    ceiling.policy["owner"]["effort_ceiling"] = json!("medium");
    assert_eq!(reason(&ceiling, OPUS), Some("effort_above_ceiling"));
    let fable = setup(
        Kind::Implementation,
        AccountClient::ClaudeCode,
        Some(FABLE),
        None,
    );
    assert_eq!(reason(&fable, FABLE), Some("fable_not_allowed"));
    let mut metered = opus_at(None);
    for account in [CLAUDE_1, CLAUDE_2] {
        metered.account(account).unavailable = Some("metered");
    }
    assert_eq!(reason(&metered, OPUS), Some("metered"));
}

#[test]
fn a_short_claude_name_is_paused_with_its_family() {
    let paused = |setup: &Setup, client, model| {
        let policy = ActivePolicy::parse(setup.policy.to_string().as_bytes()).unwrap();
        policy.model_paused(PROJECT, client, model)
    };
    let claude = AccountClient::ClaudeCode;
    let mut setup = Setup::new(Kind::Implementation);
    assert!(!paused(&setup, claude, "opus"));
    setup.pause("claude_code", OPUS);
    // A full name is compared as it is.
    for (model, stops) in [
        ("opus", true),
        ("opus[1m]", true),
        ("sonnet", false),
        ("claude-opus-5-6", false),
    ] {
        assert_eq!(paused(&setup, claude, model), stops, "{model}");
    }
    assert!(!paused(&setup, AccountClient::OpenCode2, "opus"));
    let pauses = setup.policy["paused_models"].take();
    setup.policy["paused_models"] = json!([]);
    for (project, stops) in [(PROJECT, true), (TASK, false)] {
        setup.policy["projects"] = json!({});
        setup.policy["projects"][project]["paused_models"] = pauses.clone();
        assert_eq!(paused(&setup, claude, "opus"), stops, "{project}");
    }
}

/// Event: the owner pauses a model, and a lead names an alias that can start it.
#[test]
fn an_alias_is_paused_with_every_family_it_can_start() {
    for (model, stopped) in [
        (OPUS, &["best", "default", "opusplan", "opusplan[1m]"][..]),
        ("claude-sonnet-5-5", &["opusplan", "opusplan[1m]"][..]),
        ("claude-haiku-5-5", &[][..]),
    ] {
        let mut setup = Setup::new(Kind::Implementation);
        setup.pause("claude_code", model);
        let policy = ActivePolicy::parse(setup.policy.to_string().as_bytes()).unwrap();
        for name in ["best", "default", "opusplan", "opusplan[1m]"] {
            let paused = policy.model_paused(PROJECT, AccountClient::ClaudeCode, name);
            assert_eq!(paused, stopped.contains(&name), "{name} beside {model}");
        }
    }
}
