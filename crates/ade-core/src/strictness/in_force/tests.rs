use super::*;
use crate::wire::tasks::{TaskActor, TaskCiRequirement, TaskHandin};

mod destination;
mod texts;

fn policy(independence: TaskIndependence, rounds: u64, ci: TaskCiChecks) -> TaskPolicy {
    TaskPolicy {
        prefix: "SHOP".into(),
        target: target("main"),
        independence,
        max_review_rounds: rounds,
        handin: TaskHandin {
            pushed: true,
            ci: ci.clone(),
        },
        ci,
        refuse_attribution: true,
        require_files_named: true,
    }
}

fn target(branch: &str) -> TaskTarget {
    TaskTarget {
        branch: branch.into(),
        remote: None,
    }
}

fn one_check() -> TaskCiChecks {
    TaskCiChecks::Required {
        required: vec![TaskCiRequirement {
            check: "gate".into(),
            workflow: None,
            events: None,
            refs: None,
            runner: None,
        }],
    }
}

/// Chosen at this minute of the same hour.
fn chosen(step: StrictnessStep, minute: u8) -> Strictness {
    Strictness {
        step,
        own: None,
        by: TaskActor::Owner,
        at: format!("2026-01-02T03:{minute:02}:00.000Z"),
    }
}

fn steps(
    policy: TaskPolicy,
    project: Option<StrictnessStep>,
    branches: &[(&str, StrictnessStep)],
) -> Steps {
    Steps {
        policy,
        project: project.map(|step| chosen(step, 1)),
        branches: branches
            .iter()
            .map(|(name, step)| ((*name).into(), chosen(*step, 2)))
            .collect(),
        two_makers: OnceCell::new(),
        previous_presets: false,
    }
}

fn link(branch: Option<&str>, step: Option<StrictnessStep>) -> Link {
    Link {
        target: branch.map(target),
        strictness: step.map(|step| chosen(step, 3)),
    }
}

fn counts(steps: &Steps, line: &[Link]) -> Option<(StrictnessStep, StrictnessSource)> {
    let judged = steps.in_force(line.to_vec()).unwrap();
    judged.step.map(|step| (step.step, step.source))
}

#[test]
fn without_a_step_the_policy_holds_field_by_field() {
    for policy in [
        policy(TaskIndependence::Role, 2, TaskCiChecks::None),
        policy(TaskIndependence::Vendor, 5, TaskCiChecks::All),
        policy(TaskIndependence::None, 1, one_check()),
    ] {
        let steps = steps(policy.clone(), None, &[]);
        for line in [
            vec![link(None, None)],
            vec![link(None, None), link(None, None)],
        ] {
            let judged = steps.in_force(line).unwrap();
            assert_eq!(judged.step, None);
            assert_eq!(judged.policy, policy);
            assert!(!judged.own_target);
        }
        let elsewhere = steps
            .in_force(vec![link(None, None), link(Some("try"), None)])
            .unwrap();
        assert_eq!(elsewhere.step, None);
        assert_eq!(
            elsewhere.policy,
            TaskPolicy {
                target: target("try"),
                ..policy
            }
        );
        assert!(elsewhere.own_target);
    }
}

#[test]
fn each_step_lays_its_values_over_the_policy() {
    use StrictnessStep::{Careful, Draft, Fast, Maximum, Usual};
    for (step, independence, rounds, files_named, ci, without_ci) in [
        (
            Draft,
            TaskIndependence::None,
            1,
            false,
            TaskCiChecks::None,
            TaskCiChecks::None,
        ),
        (
            Fast,
            TaskIndependence::Role,
            1,
            true,
            TaskCiChecks::None,
            TaskCiChecks::None,
        ),
        (
            Usual,
            TaskIndependence::Role,
            2,
            true,
            one_check(),
            TaskCiChecks::None,
        ),
        (
            Careful,
            TaskIndependence::Vendor,
            2,
            true,
            one_check(),
            TaskCiChecks::All,
        ),
        (
            Maximum,
            TaskIndependence::Vendor,
            4,
            true,
            one_check(),
            TaskCiChecks::All,
        ),
    ] {
        for (set, merged) in [(one_check(), ci), (TaskCiChecks::None, without_ci)] {
            let by_hand = policy(TaskIndependence::Role, 7, set.clone());
            let judged = steps(by_hand.clone(), Some(step), &[])
                .in_force(vec![Link::default()])
                .unwrap();
            let handin = if matches!(step, Draft | Fast) {
                TaskCiChecks::None
            } else {
                set
            };
            assert_eq!(
                judged.policy,
                TaskPolicy {
                    independence,
                    max_review_rounds: rounds,
                    ci: merged,
                    handin: TaskHandin {
                        pushed: true,
                        ci: handin
                    },
                    require_files_named: files_named,
                    ..by_hand
                },
                "{step:?}"
            );
        }
    }
}

#[test]
fn a_step_gives_a_start_its_risk_unless_the_work_is_critical() {
    use StrictnessStep::{Careful, Draft, Fast, Maximum, Own, Usual};
    let risks = |kind| [Draft, Fast, Usual, Careful, Maximum, Own].map(|step| risk(kind, step));
    let (low, high) = (Some(Risk::Low), Some(Risk::High));
    assert_eq!(
        risks(TaskKind::Implementation),
        [low, low, None, None, high, None]
    );
    assert_eq!(
        risks(TaskKind::Critical),
        [None, None, None, None, high, None]
    );
}

#[test]
fn the_nearest_choice_counts() {
    use StrictnessSource::{Branch, Parent, Project, Task};
    use StrictnessStep::{Careful, Draft, Fast, Usual};
    let steps = steps(
        policy(TaskIndependence::Role, 2, TaskCiChecks::None),
        Some(Usual),
        &[("try", Draft), ("release", Careful)],
    );
    for (line, expected) in [
        (vec![link(None, None)], (Usual, Project)),
        (vec![link(Some("other"), None)], (Usual, Project)),
        (vec![link(Some("Try"), None)], (Usual, Project)),
        (vec![link(Some("try"), None)], (Draft, Branch)),
        (vec![link(Some("release"), Some(Fast))], (Fast, Task)),
        // A child goes where its parent goes, and takes its step along.
        (
            vec![link(Some("try"), None), link(None, None)],
            (Draft, Branch),
        ),
        (
            vec![link(None, Some(Fast)), link(None, None), link(None, None)],
            (Fast, Parent),
        ),
        (
            vec![link(None, Some(Fast)), link(None, Some(Careful))],
            (Careful, Task),
        ),
        (
            vec![link(None, Some(Fast)), link(Some("main"), None)],
            (Fast, Parent),
        ),
    ] {
        assert_eq!(counts(&steps, &line), Some(expected), "{line:?}");
    }
    let judged = steps
        .in_force(vec![link(Some("try"), None), link(None, None)])
        .unwrap();
    assert_eq!(judged.policy.target, target("try"));
    assert_eq!(judged.step.unwrap().at, chosen(Draft, 2).at);
}

/// Event: a part of "copy the test server", which may break, changes `main`.
#[test]
fn a_part_merged_elsewhere_loosens_neither_place() {
    use StrictnessSource::{Branch, Parent, Project};
    use StrictnessStep::{Careful, Draft, Fast, Usual};
    let by_hand = policy(TaskIndependence::Vendor, 3, one_check());
    let with_project = steps(
        by_hand.clone(),
        Some(Usual),
        &[("try", Draft), ("release", Careful)],
    );
    for (line, expected) in [
        (
            vec![link(Some("try"), None), link(Some("main"), None)],
            (Usual, Project),
        ),
        (
            vec![link(None, None), link(Some("try"), None)],
            (Usual, Project),
        ),
        (
            vec![link(None, Some(Draft)), link(Some("release"), None)],
            (Careful, Branch),
        ),
        (
            vec![link(None, Some(Careful)), link(Some("try"), None)],
            (Careful, Parent),
        ),
        // The way back from `try` is one more place, and `main` is not loosened on it either.
        (
            vec![
                link(None, None),
                link(Some("try"), None),
                link(Some("main"), None),
            ],
            (Usual, Project),
        ),
    ] {
        assert_eq!(counts(&with_project, &line), Some(expected), "{line:?}");
    }

    // A place without a step keeps its policy.
    let without = steps(by_hand.clone(), None, &[("try", Draft)]);
    for (line, place) in [
        (
            vec![link(Some("try"), None), link(Some("main"), None)],
            "main",
        ),
        (
            vec![link(None, Some(Fast)), link(Some("other"), None)],
            "other",
        ),
        (vec![link(None, None), link(Some("try"), None)], "try"),
    ] {
        let judged = without.in_force(line).unwrap();
        assert_eq!(judged.step, None, "{place}");
        assert_eq!(
            judged.policy,
            TaskPolicy {
                target: target(place),
                ..by_hand.clone()
            }
        );
    }
}

#[test]
fn a_mixed_step_takes_each_value_from_the_stricter_place() {
    let tested = Strictness {
        own: Some(StrictnessValues {
            tests: StrictnessTests::All,
            review: StrictnessReview::None,
            rounds: 3,
            care: StrictnessCare::Go,
            ci: StrictnessCi::Skip,
        }),
        ..chosen(StrictnessStep::Own, 9)
    };
    let steps = steps(
        policy(TaskIndependence::Vendor, 2, one_check()),
        None,
        &[("try", StrictnessStep::Fast)],
    );
    let parent = Link {
        target: None,
        strictness: Some(tested.clone()),
    };
    let judged = steps
        .in_force(vec![parent, link(Some("try"), None)])
        .unwrap();
    assert_eq!(
        judged.step,
        Some(StrictnessInForce {
            step: StrictnessStep::Own,
            source: StrictnessSource::Mixed,
            values: StrictnessValues {
                tests: StrictnessTests::All,
                review: StrictnessReview::Session,
                rounds: 3,
                care: StrictnessCare::Look,
                ci: StrictnessCi::Skip,
            },
            by: TaskActor::Owner,
            at: tested.at,
        })
    );
    assert_eq!(judged.policy.independence, TaskIndependence::Role);
    assert_eq!(judged.policy.max_review_rounds, 3);
    assert_eq!(judged.policy.ci, TaskCiChecks::None);
}
