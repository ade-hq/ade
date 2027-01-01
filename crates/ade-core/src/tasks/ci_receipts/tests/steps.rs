//! What a task's step changes for the checks of its commit (strictness.md 2 and 3).

use super::*;
use crate::wire::{
    strictness::{Strictness, StrictnessStep},
    tasks::TaskActor,
};

/// The person gives this step to the task itself.
fn choose(paths: &dyn Paths, task_id: &str, step: StrictnessStep) {
    let chosen = Strictness {
        step,
        own: None,
        by: TaskActor::Owner,
        at: "2026-01-02T03:04:05.000Z".into(),
    };
    let changed = open_db(paths)
        .execute(
            "UPDATE tasks SET strictness = ?2 WHERE id = ?1",
            params![task_id, json!(chosen).to_string()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

fn task_ci(store: &Store, task_id: &str) -> State {
    let reference = TaskRef::Id {
        task_id: task_id.into(),
    };
    store.task(&reference).unwrap().unwrap().summary.ci
}

#[test]
fn a_commit_is_judged_by_the_strictest_task_that_offers_it() {
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let policy = task_policy(TaskCiChecks::None);
    let first = seed_task(&mut store, paths, &policy);
    let second = seed_task(&mut store, paths, &policy);
    let asked = |store: &Store, head: &str| {
        let one = Commits::one(store, PROJECT, head)
            .unwrap()
            .merge_checks(PROJECT, head)
            .unwrap();
        let mut all = Commits::all(store).unwrap();
        assert_eq!(all.merge_checks(PROJECT, head).unwrap(), one);
        one.unwrap()
    };
    assert_eq!(asked(&store, HEAD), TaskCiChecks::None);
    choose(paths, &first, StrictnessStep::Careful);
    assert_eq!(asked(&store, HEAD), TaskCiChecks::All);

    // The checks the person named stay as they are, and a skipping task does not loosen another.
    store
        .put_task_policy(PROJECT, &task_policy(required()))
        .unwrap();
    assert_eq!(asked(&store, HEAD), required());
    choose(paths, &first, StrictnessStep::Draft);
    assert_eq!(asked(&store, HEAD), required());
    choose(paths, &second, StrictnessStep::Fast);
    // Both skip them now, and the branch they are merged into still asks for its own.
    assert_eq!(asked(&store, HEAD), required());
    // Nobody offers this one, so the project's own checks count.
    assert_eq!(asked(&store, OTHER), required());
    // A project that asks for none leaves two tasks that skip them with none.
    store
        .put_task_policy(PROJECT, &task_policy(TaskCiChecks::None))
        .unwrap();
    assert_eq!(asked(&store, HEAD), TaskCiChecks::None);
}

#[test]
fn a_task_that_skips_ci_hears_nothing_of_its_commit() {
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let policy = task_policy(TaskCiChecks::None);
    let skipping = seed_task(&mut store, paths, &policy);
    let asking = seed_task(&mut store, paths, &policy);
    choose(paths, &skipping, StrictnessStep::Draft);
    choose(paths, &asking, StrictnessStep::Careful);

    let reading = FakeGh::new(api_fixture(&[failing_gate()]));
    let mut receipts = fetch(&reading, &required()).unwrap();
    let (result, events) = store
        .save_ci(
            PROJECT,
            HEAD,
            &required(),
            &mut receipts,
            now(),
            Some(State::Missing),
        )
        .unwrap();
    assert_eq!(result.state, State::Failed);
    let (mut shown, mut told) = (Vec::new(), Vec::new());
    for event in events {
        match event {
            SubscriptionData::TaskUpdated(update) => shown.push(update.task),
            SubscriptionData::MailUpdated(mail) => told.push(mail.message.task_id),
            _ => {}
        }
    }
    assert!(!shown.is_empty());
    for task in shown {
        assert_eq!(task.id, asking);
        assert_eq!(task.ci, State::Failed);
        assert_eq!(task.strictness.unwrap().step, StrictnessStep::Careful);
    }
    assert_eq!(told, [Some(asking.clone())]);
    assert_eq!(task_ci(&store, &asking), State::Failed);
    assert_eq!(task_ci(&store, &skipping), State::None);
}

/// Event: the project requires `gate`, a small fix is set to Draft, and `gate` fails on its commit.
/// Its merge waits for that check, so a silent red would leave the task standing with nobody
/// knowing (strictness.md 3).
#[test]
fn a_task_that_skips_ci_hears_of_the_check_its_branch_requires() {
    let fixture = FakeGh::new([]);
    let paths = fixture.platform.paths.as_ref();
    let guard = fixture.platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(paths, &guard).unwrap();
    let policy = task_policy(required());
    let loose = seed_task(&mut store, paths, &policy);
    choose(paths, &loose, StrictnessStep::Draft);

    let reading = FakeGh::new(api_fixture(&[failing_gate()]));
    let mut receipts = fetch(&reading, &required()).unwrap();
    let (result, events) = store
        .save_ci(
            PROJECT,
            HEAD,
            &required(),
            &mut receipts,
            now(),
            Some(State::Missing),
        )
        .unwrap();
    assert_eq!(result.state, State::Failed);
    let (mut shown, mut told) = (Vec::new(), Vec::new());
    for event in events {
        match event {
            SubscriptionData::TaskUpdated(update) => shown.push(update.task),
            SubscriptionData::MailUpdated(mail) => told.push(mail.message.task_id),
            _ => {}
        }
    }
    assert!(!shown.is_empty());
    for task in shown {
        assert_eq!(task.id, loose);
        assert_eq!(task.ci, State::Failed);
        assert_eq!(task.strictness.unwrap().step, StrictnessStep::Draft);
        assert_eq!(task.destination_checks, Some(required()));
    }
    assert_eq!(told, [Some(loose.clone())]);
    assert_eq!(task_ci(&store, &loose), State::Failed);

    // The same result read again tells nobody a second time.
    let (_, events) = store
        .save_ci(
            PROJECT,
            HEAD,
            &required(),
            &mut receipts,
            now(),
            Some(State::Failed),
        )
        .unwrap();
    let again = events
        .iter()
        .filter(|event| matches!(event, SubscriptionData::MailUpdated(_)))
        .count();
    assert_eq!(again, 0);
}

#[test]
fn a_step_asks_for_the_checks_that_the_policy_leaves_out() {
    let rows = [
        workflow_job(1, 5, 1, "unit", "success"),
        workflow_job(2, 5, 1, "gate", "success"),
    ];
    let core = RunningCore::start(FakeGh::new(api_fixture(&rows)));
    let service = core.service.as_ref();
    let store = service.store_handle().unwrap();
    let paths = service.platform.paths.as_ref();
    let policy = task_policy(TaskCiChecks::None);
    let task_id = seed_task(&mut store.lock().unwrap(), paths, &policy);
    let target = Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge);
    assert_eq!(refresh(service, &target, true).unwrap().state, State::None);
    assert!(!core.asked.lock().unwrap().contains(&checks_endpoint()));

    choose(paths, &task_id, StrictnessStep::Careful);
    assert_eq!(
        refresh(service, &target, true).unwrap().state,
        State::Passed
    );
    assert_eq!(task_ci(&store.lock().unwrap(), &task_id), State::Passed);

    // Back on a step without CI the stored result no longer counts.
    choose(paths, &task_id, StrictnessStep::Fast);
    assert_eq!(refresh(service, &target, true).unwrap().state, State::None);
    assert_eq!(task_ci(&store.lock().unwrap(), &task_id), State::None);
}

#[test]
fn without_an_origin_a_step_adds_no_lock_and_the_policys_own_stays() {
    let fixture = FakeGh::new([]);
    *fixture.origin.lock().unwrap() = None;
    let core = RunningCore::start(fixture);
    let service = core.service.as_ref();
    let store = service.store_handle().unwrap();
    let paths = service.platform.paths.as_ref();
    let policy = task_policy(TaskCiChecks::None);
    let task_id = seed_task(&mut store.lock().unwrap(), paths, &policy);
    choose(paths, &task_id, StrictnessStep::Careful);
    let read = || read_fresh(service, PROJECT, HEAD, TaskWaitForChecks::Merge).state;
    assert_eq!(read(), State::None);
    assert_eq!(task_ci(&store.lock().unwrap(), &task_id), State::None);
    let condition = Condition {
        index: 0,
        target: Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge),
        newer: None,
        attempt: None,
    };
    let refused = condition
        .result(&store.lock().unwrap(), &service.ci_receipts)
        .unwrap_err();
    assert_eq!(refused.details["reason"], "ci_not_required");

    // The person set this one by hand, so it holds until they change it.
    store
        .lock()
        .unwrap()
        .put_task_policy(PROJECT, &task_policy(TaskCiChecks::All))
        .unwrap();
    assert_eq!(read(), State::Unavailable);
}
