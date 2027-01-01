//! A step of a task keeps the merge checks of the branch the task is merged into
//! (strictness.md 3). Usual takes the merge checks of the saved policy, Careful and Maximum ask
//! for all of them, Draft and Fast for none.

use super::*;

fn asked(steps: &Steps, line: Vec<Link>) -> (TaskCiChecks, Option<TaskCiChecks>) {
    let judged = steps.in_force(line).unwrap();
    (judged.policy.ci, judged.destination_checks)
}

/// Event: a small fix for `main`, which waits for the project's checks, is set to Fast.
#[test]
fn a_loose_task_step_keeps_the_checks_of_its_branch() {
    use StrictnessStep::{Careful, Draft, Fast, Usual};
    let named = steps(
        policy(TaskIndependence::Role, 2, one_check()),
        Some(Usual),
        &[("try", Draft)],
    );
    for step in [Draft, Fast] {
        let line = vec![link(None, Some(step))];
        assert_eq!(
            counts(&named, &line),
            Some((step, StrictnessSource::Task)),
            "{step:?}"
        );
        let judged = named.in_force(line).unwrap();
        assert_eq!(judged.policy.ci, one_check(), "{step:?}");
        assert_eq!(judged.destination_checks, Some(one_check()), "{step:?}");
        // The hand-in keeps the rule of the step.
        assert_eq!(judged.policy.handin.ci, TaskCiChecks::None, "{step:?}");
    }
    // A step that asks for checks itself gets nothing from the branch.
    assert_eq!(
        asked(&named, vec![link(None, Some(Careful))]),
        (one_check(), None)
    );
    // A branch that is loose itself adds nothing.
    assert_eq!(
        asked(&named, vec![link(Some("try"), Some(Fast))]),
        (TaskCiChecks::None, None)
    );

    // The project names no checks, and only the branch at Careful asks for all of them.
    let all = steps(
        policy(TaskIndependence::Role, 2, TaskCiChecks::None),
        Some(Usual),
        &[("release", Careful)],
    );
    assert_eq!(
        asked(&all, vec![link(Some("release"), Some(Fast))]),
        (TaskCiChecks::All, Some(TaskCiChecks::All))
    );
    assert_eq!(
        asked(&all, vec![link(None, Some(Fast))]),
        (TaskCiChecks::None, None)
    );

    // Without any step of a place the saved policy is what the branch asks for.
    let by_hand = steps(policy(TaskIndependence::Role, 2, one_check()), None, &[]);
    assert_eq!(
        asked(&by_hand, vec![link(None, Some(Draft))]),
        (one_check(), Some(one_check()))
    );
}

/// Event: the task at Fast is split, one part gets Draft, and the task is then moved to `try`.
#[test]
fn a_part_and_a_new_target_resolve_the_checks_again() {
    use StrictnessSource::{Parent, Task};
    use StrictnessStep::{Careful, Draft, Fast, Usual};
    let named = steps(
        policy(TaskIndependence::Role, 2, one_check()),
        Some(Usual),
        &[("try", Draft)],
    );
    // A part without a step of its own takes the task's, and the checks of `main` with it.
    let inherits = vec![link(None, Some(Fast)), link(None, None)];
    assert_eq!(counts(&named, &inherits), Some((Fast, Parent)));
    assert_eq!(asked(&named, inherits), (one_check(), Some(one_check())));
    // A part with its own step uses that step, and `main` still asks.
    let own = vec![link(None, Some(Careful)), link(None, Some(Draft))];
    assert_eq!(counts(&named, &own), Some((Draft, Task)));
    assert_eq!(asked(&named, own), (one_check(), Some(one_check())));
    // The same task, retargeted to the loose branch and back.
    assert_eq!(
        asked(&named, vec![link(Some("try"), Some(Fast))]),
        (TaskCiChecks::None, None)
    );
    assert_eq!(
        asked(&named, vec![link(Some("main"), Some(Fast))]),
        (one_check(), Some(one_check()))
    );

    // A part that is merged into a careful branch asks for the checks by its own step there, so
    // nothing is the branch's alone.
    let careful = steps(
        policy(TaskIndependence::Role, 2, one_check()),
        Some(Usual),
        &[("release", Careful)],
    );
    let moved = vec![link(None, Some(Fast)), link(Some("release"), None)];
    assert_eq!(asked(&careful, moved), (one_check(), None));
}
