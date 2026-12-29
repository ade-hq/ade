//! ADE-1142: generated defaults and the unchanged evaluator over synthetic inputs.
use super::*;

const KINDS: [Kind; 9] = [
    Kind::Standing,
    Kind::Client,
    Kind::Helper,
    Kind::Routine,
    Kind::Research,
    Kind::Implementation,
    Kind::Review,
    Kind::Critical,
    Kind::Design,
];

fn only(kind: Kind, client: AccountClient) -> Setup {
    let mut setup = Setup::new(kind);
    setup
        .snapshot
        .accounts
        .retain(|account| account.client == client);
    if kind == Kind::Review {
        // Authorship and an independent role are still checked on a real review.
        let review = setup.review(&[&[TaskVendor::Openai]]);
        review.independence = TaskIndependence::Role;
    }
    setup
}

#[test]
fn each_subscription_has_its_own_qualified_choice_in_all_nine_kinds() {
    let mut missing = Vec::new();
    for client in [
        AccountClient::Antigravity,
        AccountClient::Codex,
        AccountClient::ClaudeCode,
    ] {
        for kind in KINDS {
            let setup = only(kind, client);
            let decision = setup.decide();
            let selected_in_kind = match &decision.outcome {
                Outcome::Selected(row) if row.tuple.client == client => {
                    decision.candidates.iter().any(|candidate| {
                        candidate.kind == kind
                            && candidate.account_id.as_deref() == Some(row.account_id.as_str())
                            && candidate.tuple.model == row.tuple.model
                            && candidate.blockers.is_empty()
                    })
                }
                _ => false,
            };
            if !selected_in_kind {
                missing.push(format!(
                    "{client:?}/{kind:?}: {} ({:?})",
                    outcome(&decision),
                    decision.kind
                ));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing default choices:\n{}",
        missing.join("\n")
    );
}

#[test]
fn autoselection_falls_back_after_capacity_without_changing_the_saved_table() {
    let mut setup = only(Kind::Implementation, AccountClient::Codex);
    let rows = json!([
        option("codex", SOL, 4, Some("high")),
        option("codex", "gpt-6.1-terra", 2, Some("medium")),
    ]);
    setup.table("implementation", rows.clone());
    let before = setup.policy.clone();
    let first = setup.decide();
    assert_eq!(outcome(&first), SOL_1);
    setup.snapshot.capacity_blocks.push(CapacityBlock {
        client: AccountClient::Codex,
        model: SOL.into(),
        effort: None,
        at: NOW - MINUTE,
    });
    let next = setup.decide();
    let Outcome::Selected(next) = next.outcome else {
        panic!("expected fallback: {next:?}");
    };
    assert_eq!(next.tuple.model, "gpt-6.1-terra");
    assert_eq!(next.launch_effort, Some(Effort::Medium));
    assert_eq!(setup.policy, before);
}
