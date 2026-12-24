use serde_json::{Value, json};

use super::*;
use crate::{
    usage::fixture::{AccountSpec, Fixture},
    wire::{accounts::AccountClient, strictness::StrictnessCare, tasks::TaskIndependence},
};

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";

fn shop() -> Fixture {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    fixture.account(AccountSpec::new("claude-1", AccountClient::ClaudeCode, 1));
    fixture.account(AccountSpec::new("codex-1", AccountClient::Codex, 1));
    fixture
}

fn keep(store: &Store, policy: &TaskPolicy, step: &str) {
    let step: Value = json!({"step":step,"by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    store
        .connection()
        .execute(
            "UPDATE projects SET agent_mode = 'team', task_policy = ?1, strictness = ?2",
            [json!(policy).to_string(), step.to_string()],
        )
        .unwrap();
}

fn by_hand() -> TaskPolicy {
    serde_json::from_value(json!({
        "prefix":"SHOP","target":{"branch":"main","remote":"origin"},"independence":"vendor",
        "max_review_rounds":3,"handin":{"pushed":true,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":true
    }))
    .unwrap()
}

fn saved(store: &Store, policy: &TaskPolicy, checks: bool) -> Result<Saved, TaskFault> {
    let args = TaskPolicySetArgs {
        project_id: PROJECT.into(),
        policy: policy.clone(),
    };
    save(store, &Caller::Owner, &args, checks, 7).map(Option::unwrap)
}

#[test]
fn what_the_page_saves_is_what_it_reads_again() {
    let gate = json!({"mode":"required","required":[{"check":"gate","events":["push"]}]});
    let gate = serde_json::from_value(gate).unwrap();
    let lists = [TaskCiChecks::None, TaskCiChecks::All, gate];
    let edits: [fn(&mut TaskPolicy); 9] = [
        |_| {},
        |policy| policy.prefix = "GO".into(),
        |policy| {
            // Without a review no report can name a file.
            policy.independence = TaskIndependence::None;
            policy.require_files_named = false;
        },
        |policy| policy.independence = TaskIndependence::Vendor,
        |policy| policy.max_review_rounds = 5,
        |policy| policy.ci = TaskCiChecks::None,
        |policy| policy.ci = TaskCiChecks::All,
        |policy| policy.handin.ci = TaskCiChecks::All,
        |policy| {
            policy.ci = TaskCiChecks::None;
            policy.handin.ci = TaskCiChecks::None;
        },
    ];
    let shop = shop();
    shop.with(|store| {
        for step in ["draft", "fast", "usual", "careful"] {
            for (ci, handin) in lists
                .iter()
                .flat_map(|ci| lists.iter().map(move |own| (ci, own)))
            {
                let mut stored = by_hand();
                stored.ci = ci.clone();
                stored.handin.ci = handin.clone();
                keep(store, &stored, step);
                for checks in [true, false] {
                    let before = shown(store, PROJECT, &stored, checks).unwrap();
                    for (n, edit) in edits.iter().enumerate() {
                        let mut choice = before.clone();
                        edit(&mut choice);
                        let after = saved(store, &choice, checks).unwrap();
                        let at = format!("{step}, {ci:?}, {handin:?}, {checks}, edit {n}");
                        assert_eq!(after.shown, choice, "{at}");
                        if choice == before {
                            assert_eq!(after.step, None, "{at}");
                            assert_eq!(after.policy, stored, "{at}");
                        }
                        // Taken away, the step gives the review back as the person had set it.
                        let kept = (after.policy.independence, after.policy.max_review_rounds);
                        assert_eq!(kept, (TaskIndependence::Vendor, 3), "{at}");
                    }
                }
            }
        }
    });
}

#[test]
fn a_choice_that_a_step_holds_makes_a_step_of_its_own() {
    let shop = shop();
    shop.with(|store| {
        keep(store, &by_hand(), "usual");
        let before = shown(store, PROJECT, &by_hand(), true).unwrap();
        assert_eq!(before.independence, TaskIndependence::Role);
        assert_eq!(before.max_review_rounds, 2);

        let mut target = before.clone();
        target.target.branch = "release".into();
        let after = saved(store, &target, true).unwrap();
        assert_eq!(after.step, None);
        assert_eq!(after.policy.target.branch, "release");

        let mut loose = before.clone();
        loose.independence = TaskIndependence::None;
        loose.max_review_rounds = 1;
        let step = saved(store, &loose, true).unwrap().step.unwrap();
        assert_eq!(
            (step.step, step.by),
            (StrictnessStep::Own, TaskActor::Owner)
        );
        let own = step.own.unwrap();
        assert_eq!((own.review, own.rounds), (StrictnessReview::None, 1));
        assert_eq!(
            (own.care, own.ci),
            (StrictnessCare::Ask, StrictnessCi::Project)
        );

        // The page asks for another maker, and the only account of one is gone.
        store
            .connection()
            .execute(
                "UPDATE accounts SET removed_at = 1 WHERE id = 'codex-1'",
                [],
            )
            .unwrap();
        let mut strict = before;
        strict.independence = TaskIndependence::Vendor;
        let refused = saved(store, &strict, true).unwrap_err();
        assert_eq!(refused.details["reason"], "one_maker");
        assert!(saved(store, &target, true).is_ok());
    });
}

#[test]
fn checks_that_only_the_step_asks_for_are_looked_up() {
    let shop = shop();
    shop.with(|store| {
        assert!(!asks_for_checks(store, PROJECT).unwrap());
        let mut policy = by_hand();
        keep(store, &policy, "usual");
        assert!(!asks_for_checks(store, PROJECT).unwrap());
        keep(store, &policy, "careful");
        assert!(asks_for_checks(store, PROJECT).unwrap());
        let ci = |checks| shown(store, PROJECT, &by_hand(), checks).unwrap().ci;
        assert_eq!(
            (ci(true), ci(false)),
            (TaskCiChecks::All, TaskCiChecks::None)
        );
        policy.ci = TaskCiChecks::All;
        keep(store, &policy, "careful");
        assert!(!asks_for_checks(store, PROJECT).unwrap());
    });
}
