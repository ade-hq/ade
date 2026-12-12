//! A CI result in an `event.wait` answer and the notice about it
//! (tasks.md 4.2).

use super::*;
use crate::{
    store::tasks::Inbox,
    tasks::{mail, wait},
    wire::{
        agents::AdapterAgentMode,
        control::ControlSet,
        tasks::{EventWaitArgs, EventWaitResultState, TaskHolder, TaskWaitForChecks},
    },
};

/// A team project with a task whose head is `HEAD`, held by a session lead.
fn lead_of_the_task(service: &Service) -> Caller {
    let store = service.store_handle().unwrap();
    seed_task(
        &mut store.lock().unwrap(),
        service.platform.paths.as_ref(),
        &task_policy(required()),
    );
    store
        .lock()
        .unwrap()
        .apply(&[Change::SetAgentMode {
            project: PROJECT,
            mode: AdapterAgentMode::Team,
        }])
        .unwrap();
    Caller::Cli {
        project_id: Some(PROJECT.into()),
        seat: Some(ControlSet::Lead),
        session: Some("lead-fixture".into()),
    }
}

fn wait_for(targets: Value, wait_ms: u64) -> EventWaitArgs {
    serde_json::from_value(json!({"for":targets,"wait_ms":wait_ms})).unwrap()
}

fn run<T>(test: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test)
}

#[test]
fn a_ci_result_in_met_does_not_come_again_as_a_notice() {
    let core = RunningCore::start(FakeGh::new(api_fixture(&[gate()])));
    let service = &core.service;
    let store = service.store_handle().unwrap();
    let lead = lead_of_the_task(service);
    let target = Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge);
    assert_eq!(
        refresh(service, &target, true).unwrap().state,
        State::Passed
    );
    let holder = TaskHolder::Cli {
        session: "lead-fixture".into(),
    };
    let unread = || {
        store
            .lock()
            .unwrap()
            .mail_open(
                Inbox {
                    project_id: PROJECT,
                    holder: &holder,
                    task_id: None,
                },
                true,
                10,
                &[],
            )
            .unwrap()
    };
    assert_eq!(unread().len(), 1, "the lead has the ci_final notice");
    // As after a restart: the reader has read nothing, the evidence is stored.
    service.ci_receipts.observed.lock().unwrap().clear();
    let args = wait_for(
        json!([{"kind":"mail"},{"kind":"ci","project_id":PROJECT,"head":HEAD}]),
        0,
    );
    let finished = || {
        run(async {
            let (connection, _abort) = service.hub.attach();
            wait::prepare(service, &lead, &args)
                .unwrap()
                .finish(connection)
                .await
                .unwrap()
        })
    };
    // An inbox answer that is thrown away.
    let inbox = || {
        let args = serde_json::from_value(json!({})).unwrap();
        let store = store.lock().unwrap();
        mail::inbox(service, &store, &lead, &args)
            .unwrap()
            .0
            .messages
    };
    let (answer, delivery) = finished();
    assert_eq!(answer.state, EventWaitResultState::Met);
    assert_eq!(answer.met.len(), 1, "{:?}", answer.met);
    assert_eq!(answer.met[0].index, 1);
    assert!(answer.messages.is_empty(), "{:?}", answer.messages);
    assert_eq!(
        unread().len(),
        1,
        "consumed only once the answer is written"
    );
    assert!(inbox().is_empty(), "the pending answer holds the notice");
    // An answer that is never written gives it back.
    drop(delivery);
    assert_eq!(inbox().len(), 1);
    finished().1.unwrap().after_write(service)();
    assert!(unread().is_empty());
}

#[test]
fn a_ci_result_that_becomes_final_answers_within_a_second() {
    let mut running = gate();
    running["run"]["status"] = json!("in_progress");
    running["check"]["status"] = json!("in_progress");
    running["check"]["conclusion"] = Value::Null;
    let core = RunningCore::start(FakeGh::new(api_fixture(&[running])));
    let service = &core.service;
    let lead = lead_of_the_task(service);
    let args = wait_for(
        json!([{"kind":"ci","project_id":PROJECT,"head":HEAD}]),
        60_000,
    );
    run(async {
        let (connection, _abort) = service.hub.attach();
        let wait = wait::prepare(service, &lead, &args).unwrap();
        let (answer, read) = tokio::join!(wait.finish(connection), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            *core.answers.lock().unwrap() = api_fixture(&[gate()]).into_iter().collect();
            let service = service.clone();
            tokio::task::spawn_blocking(move || {
                let target = Target::new(PROJECT, HEAD, TaskWaitForChecks::Merge);
                refresh(&service, &target, true).unwrap();
            })
            .await
            .unwrap();
            Instant::now()
        });
        assert!(read.elapsed() < Duration::from_secs(1));
        let (answer, _) = answer.unwrap();
        assert_eq!(answer.state, EventWaitResultState::Met);
        assert_eq!(answer.met.len(), 1, "{:?}", answer.met);
    });
}
