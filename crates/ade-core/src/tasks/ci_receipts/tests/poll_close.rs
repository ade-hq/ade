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

#[test]
fn an_open_head_read_stops_between_git_commands_when_the_task_closes() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let trace = calls.clone();
    let core = RunningCore::start(FakeGh::with_git(api_fixture(&[gate()]), move |args| {
        if let Some(command @ ("--show-toplevel" | "--git-common-dir")) =
            args.last().map(String::as_str)
        {
            trace.lock().unwrap().push(command.to_owned());
        }
    }));
    let service = &core.service;
    let _poll_paused = service.active_requests.blocking_write();
    let (task, target) = offered_target(service);
    let shared = service.store_handle().unwrap();
    let project = shared
        .lock()
        .unwrap()
        .project(&target.project)
        .unwrap()
        .unwrap();
    let cwd = project.canonical_path.as_path();
    let read = poll_git::Read {
        service,
        store: &shared,
        target: &target,
        project: &project,
        reason: poll_git::Reason::OpenTask,
    };
    read.run(
        cwd,
        &["rev-parse", "--path-format=absolute", "--show-toplevel"],
    )
    .expect("the read ran its first Git command while the task was open");
    close(service, &task);
    let next = read.run(
        cwd,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        ["--show-toplevel"],
        "the same read must make no further Git call after task.close"
    );
    assert_eq!(next.unwrap_err().code, "interrupted");
}

/// Pause the first Git command at the stand-in. Read the committed close with the
/// command still held, to show that the reply wait leaves the store available.
fn while_git_is_running(
    after_close: impl FnOnce(
        &std::sync::mpsc::Receiver<Duration>,
        std::sync::mpsc::SyncSender<()>,
    ) -> Duration,
) -> Duration {
    let (entered, admitted) = sync_channel(1);
    let (release, held) = sync_channel(1);
    let held = Mutex::new(held);
    let core = RunningCore::start(FakeGh::with_git(api_fixture(&[gate()]), move |args| {
        if args.last().is_some_and(|arg| arg == "--show-toplevel") {
            entered.send(()).unwrap();
            let _ = held.lock().unwrap().recv_timeout(BOUND);
        }
    }));
    let service = &core.service;
    let _poll_paused = service.active_requests.blocking_write();
    let (task, target) = offered_target(service);
    let shared = service.store_handle().unwrap();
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
        let (answered, reply) = sync_channel(1);
        scope.spawn(move || {
            let started = Instant::now();
            close(service, &task);
            let _ = answered.send(started.elapsed());
        });
        let check_by = Instant::now() + Duration::from_secs(3);
        let closed = loop {
            if shared.try_lock().is_ok_and(|store| {
                !store
                    .ci_head_is_open(&target.project, &target.head)
                    .unwrap()
            }) {
                break true;
            }
            if Instant::now() >= check_by {
                break false;
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(
            closed,
            "the close commits and releases the store while Git is held"
        );
        let elapsed = after_close(&reply, release);
        assert!(reading.join().unwrap().is_err());
        elapsed
    })
}

#[test]
fn the_close_reply_waits_for_the_git_command_already_running() {
    let elapsed = while_git_is_running(|reply, release| {
        assert_eq!(
            reply.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "task.close must not reply while the admitted Git command is still running"
        );
        release.send(()).unwrap();
        reply.recv_timeout(BOUND).unwrap()
    });
    assert!(
        elapsed < Duration::from_secs(5),
        "the reply can come as soon as Git ends, before the deadline"
    );
}

#[test]
fn the_close_reply_is_bounded_when_the_git_command_never_finishes() {
    let elapsed = while_git_is_running(|reply, release| {
        let elapsed = reply
            .recv_timeout(Duration::from_secs(7))
            .expect("task.close must answer after its five-second limit with Git still held");
        release.send(()).unwrap();
        elapsed
    });
    assert!(
        (Duration::from_secs(5)..=Duration::from_secs(7)).contains(&elapsed),
        "task.close must reply at its five-second deadline, took {elapsed:?}"
    );
}
