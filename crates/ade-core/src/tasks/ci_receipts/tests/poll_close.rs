use super::*;
use crate::wire::{
    agents::AdapterAgentMode,
    common::{AuthScheme, Principal, PrincipalKind},
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn offered_target(service: &Service) -> (String, Target) {
    let store = service.store_handle().unwrap();
    let mut store = store.lock().unwrap();
    let task = seed_task(
        &mut store,
        service.platform.paths.as_ref(),
        &task_policy(required()),
    );
    let (project, head) = store.ci_open_heads().unwrap().pop().unwrap();
    store
        .apply(&[Change::SetAgentMode {
            project: &project,
            mode: AdapterAgentMode::Team,
        }])
        .unwrap();
    (task, Target::new(&project, &head, TaskWaitForChecks::Merge))
}

fn close(service: &Arc<Service>, task: &str) {
    let principal = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let reply = service
        .dispatch_task_as(
            &Caller::Owner,
            &principal,
            json!({
                "t":"req", "id":1, "op":"task.close", "op_id":Uuid::now_v7(),
                "args":{"task_id":task,"outcome":"abandoned","withdraw":true}
            }),
        )
        .unwrap();
    assert_eq!(reply["task"]["state"], "closed");
}

#[test]
fn a_poll_selected_before_close_runs_no_git_after_the_reply() {
    let calls = Arc::new(AtomicUsize::new(0));
    let trace = calls.clone();
    let core = RunningCore::start(FakeGh::with_git(api_fixture(&[gate()]), move |args| {
        if args.last().is_some_and(|arg| arg != "--version") {
            trace.fetch_add(1, Ordering::Relaxed);
        }
    }));
    let service = &core.service;
    // Drive the selected poll explicitly, without the periodic poll racing the fixture.
    let _poll_paused = service.active_requests.blocking_write();
    let (task, target) = offered_target(service);
    close(service, &task);
    let before = calls.load(Ordering::Relaxed);
    let poll = refresh_checks(
        service,
        &target,
        true,
        None,
        Some(poll_git::Reason::OpenTask),
    );
    assert_eq!(
        calls.load(Ordering::Relaxed),
        before,
        "Git ran after task.close answered"
    );
    assert!(poll.is_err());
}

#[test]
fn close_answers_after_one_deadline_while_an_admitted_git_read_is_held() {
    let (entered, admitted) = sync_channel(1);
    let (finish, held) = sync_channel(1);
    let held = Mutex::new(held);
    let calls = Arc::new(AtomicUsize::new(0));
    let trace = calls.clone();
    let core = RunningCore::start(FakeGh::with_git(
        api_fixture(&[gate()]),
        move |args| match args.last().map(String::as_str) {
            Some("--show-toplevel") => {
                trace.fetch_add(1, Ordering::Relaxed);
                entered.send(()).unwrap();
                held.lock().unwrap().recv_timeout(BOUND).unwrap();
            }
            Some("--git-common-dir" | "origin") => {
                trace.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        },
    ));
    let service = &core.service;
    let _poll_paused = service.active_requests.blocking_write();
    let (task, target) = offered_target(service);
    thread::scope(|scope| {
        let reading = scope.spawn(|| {
            refresh_checks(
                service,
                &target,
                true,
                None,
                Some(poll_git::Reason::OpenTask),
            )
        });
        admitted.recv_timeout(BOUND).unwrap();
        let (send, reply) = sync_channel(1);
        scope.spawn(move || {
            let started = Instant::now();
            close(service, &task);
            send.send(started.elapsed()).unwrap();
        });
        let elapsed = reply.recv_timeout(Duration::from_secs(7));
        // Release the command before asserting so the core shuts down even on a red case.
        finish.send(()).unwrap();
        let elapsed = elapsed.expect("task.close answered before the held Git command finished");
        assert!(
            elapsed >= Duration::from_secs(5),
            "close skipped the admitted read"
        );
        assert!(reading.join().unwrap().is_err());
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "no second Git call after close"
        );
    });
}
