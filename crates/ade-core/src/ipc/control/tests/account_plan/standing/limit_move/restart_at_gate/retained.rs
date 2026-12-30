//! A stopped process can still look live in the store while its generation end is owed.
use super::*;
use crate::ipc::control::tests::account_plan::dispatch_wake::terminal_call;
use crate::{pty::tests_hook, store::window_close::RestoreList};
use ade_platform::Signal;

const BEFORE_RETRY: &str = "before monitor retries end";
const AFTER_TAKE: &str = "after taking retained end";

/// Release a paused writer even if a setup assertion fails.
struct ReleaseOnDrop(Arc<Gate>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

fn first_end(scene: &Scene) -> Option<EndReason> {
    store(&scene.core)
        .lock()
        .unwrap()
        .generation(scene.id(), 1)
        .unwrap()
        .unwrap()
        .end_reason
}

fn refuse_end(scene: &Scene) -> ReleaseOnDrop {
    let monitor = ReleaseOnDrop(tests_hook::park_at(BEFORE_RETRY, scene.id()));
    under_lock(&scene.core, || {
        // Ordinary exits save the ended adapter before writing the generation's end. Refuse
        // that save too so the still-live row keeps its idle evidence until the retry.
        scene
            .core
            .db()
            .execute_batch(
                "CREATE TRIGGER deny_retained_end BEFORE UPDATE ON generations
                 WHEN OLD.ended_at IS NULL AND (
                     NEW.ended_at IS NOT NULL
                     OR json_extract(NEW.launch, '$.adapter.binding.state') = 'ended'
                 )
                 BEGIN SELECT RAISE(ABORT, 'refuse the first end'); END;",
            )
            .unwrap();
    });
    monitor
}

fn allow_end(scene: &Scene, monitor: &ReleaseOnDrop) {
    assert!(monitor.0.parks_within(BOUND), "the monitor saw no owed end");
    assert_eq!(first_end(scene), None, "the first end write was refused");
    assert_eq!(scene.generations(), [1]);
    assert!(scene.moves().is_empty());
    under_lock(&scene.core, || {
        scene
            .core
            .db()
            .execute_batch("DROP TRIGGER deny_retained_end")
            .unwrap();
    });
}

async fn retain_gate_end(scene: &mut Scene) -> ReleaseOnDrop {
    scene.at_ceiling(99).await;
    let monitor = refuse_end(scene);
    scene.enforce().await.unwrap();
    allow_end(scene, &monitor);
    assert_eq!(
        adapter(&scene.core, &scene.role.terminal).unwrap()["binding"]["gate_stop"]["gate"],
        "project_threshold",
        "the limit gate owns the refused end"
    );
    monitor
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_leaves_a_refused_ordinary_exit_to_the_monitor() {
    let mut scene = Scene::new().await;
    scene.at_ceiling(99).await;
    let monitor = refuse_end(&scene);
    tests_hook::tree(&scene.core.service().pty, scene.id())
        .signal(Signal::Terminate)
        .unwrap();
    allow_end(&scene, &monitor);
    let before = adapter(&scene.core, &scene.role.terminal).unwrap();
    assert!(before["binding"]["gate_stop"].is_null());
    assert!(
        before["binding"]["idle_confirmed_at"].is_string(),
        "the fixture preserved the idle evidence needed for the gate pass"
    );

    scene.enforce().await.unwrap();
    let stamped =
        adapter(&scene.core, &scene.role.terminal).unwrap()["binding"]["gate_stop"].clone();
    let before_retry = first_end(&scene);
    drop(monitor);
    assert!(
        stamped.is_null(),
        "ADE-1167 B1: a gate pass must leave the ordinary exit unmarked, got {stamped}"
    );
    assert_eq!(
        before_retry, None,
        "the gate must leave the ordinary exit for the monitor to write"
    );

    let end = wait("the monitor stores the ordinary exit", || first_end(&scene)).await;
    assert_eq!(end, EndReason::Exited);
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
    assert!(adapter(&scene.core, &scene.role.terminal).unwrap()["binding"]["gate_stop"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_pass_after_stop_all_marks_the_role_has_no_move_side_effects() {
    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    let mut scene = Scene::with_core(core).await;
    vendor.says(20, scene.reset);
    let monitor = retain_gate_end(&mut scene).await;
    let source = transcript(&scene.role.launch);
    let relative = source.strip_prefix(&scene.pair.first.home).unwrap();
    let copied = scene.pair.second.home.join(relative);
    assert!(source.is_file(), "the source has a conversation to copy");
    assert!(!copied.try_exists().unwrap(), "the spare has no copy yet");

    let mut person = scene.core.owner().await;
    // The batch writes SetPersonStop, then pauses before the child's agent.stop.
    let child = ReleaseOnDrop(scene.core.service().pty.park_attempt_of(scene.role_id()));
    let operation = Uuid::now_v7();
    let args = json!({"project_id": scene.pair.project});
    let stop = tokio::spawn(async move {
        person
            .mutation("project.agents.stop_all", args, operation)
            .await
    });
    assert!(
        child.0.parks_within(BOUND),
        "Stop all did not admit its mark"
    );
    let mark = store(&scene.core)
        .lock()
        .unwrap()
        .person_stop(scene.role_id())
        .unwrap()
        .expect("Stop all committed the person stop before stopping the child");
    assert_eq!(mark.0, operation.to_string());
    assert_eq!(first_end(&scene), None);

    let payer = || vendor.status_after.lock().unwrap().len();
    let usage = || vendor.asked_of(&scene.pair.second);
    let before = (payer(), usage());
    scene.enforce().await.unwrap();
    let after = (
        payer(),
        usage(),
        scene.moves().len(),
        copied.try_exists().unwrap(),
    );
    let before_stop = first_end(&scene);
    drop(child);
    let stopped = stop.await.unwrap();
    drop(monitor);
    assert_eq!(
        after,
        (before.0, before.1, 0, false),
        "ADE-1167 B2: after Stop all marks the role, a gate pass makes no payer or usage question, move receipt, or transcript copy"
    );
    assert_eq!(
        before_stop, None,
        "ADE-1167 B2: the gate pass leaves the owed end for the person's stop"
    );
    assert_eq!(ok(&stopped)["failures"], json!([]), "{stopped}");
    scene.gate_ended_source("project_threshold");
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
    assert!(!copied.try_exists().unwrap());
}

async fn prepare_close(window: &mut Client) -> Value {
    window
        .mutation(
            "core.prepare_window_close",
            json!({"restore": true}),
            Uuid::now_v7(),
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_check_during_cancelled_close_keeps_a_healthy_worker_ready_for_dispatch() {
    dispatch_after_cancelled_close(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_check_during_cancelled_close_keeps_a_pending_limit_until_the_next_check() {
    dispatch_after_cancelled_close(true).await;
}

async fn dispatch_after_cancelled_close(initial_pending: bool) {
    const BRIEF: &str = "Count the rows after the window stays open";

    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    let mut scene = Scene::with_core(core).await;
    vendor.says(20, scene.reset);
    let service = scene.core.service();
    let terminal = scene.id().to_owned();
    let pending = || tests_hook::gate_pending(&service.pty, &terminal, 1);
    let mut typing = scene.core.owner().await;
    let attached = terminal_call(
        &mut typing,
        "terminal.attach",
        json!({"terminal_id":terminal,"mode":"control"}),
    )
    .await;
    let input = |data: &str| json!({"stream":attached["stream"],"expect_generation":1,"data":data});
    // Claude's unsent draft makes the normal close request leave this live generation in place.
    terminal_call(&mut typing, "terminal.input", input("RHJhZnQ=")).await;

    if initial_pending {
        // With the draft still in place, a real threshold check defers the stop.
        scene.pair.first.reading(&scene.core, 99, scene.reset);
    }
    tokio::time::timeout(BOUND, scene.enforce())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        pending(),
        initial_pending,
        "the flag before preparing the close"
    );

    let prepared = prepare_close(&mut scene.owner).await;
    let answer = ok(&prepared);
    assert_eq!(answer["stopped"], json!([]), "{prepared}");
    assert_eq!(
        answer["failures"].as_array().unwrap().len(),
        1,
        "{prepared}"
    );
    assert_eq!(
        answer["failures"][0]["role_id"], scene.role.id,
        "{prepared}"
    );
    assert_eq!(
        answer["failures"][0]["reason"], "draft_possible",
        "{prepared}"
    );
    assert!(service.window_close_pending());
    assert!(terminal_generation(&scene.core, &scene.role.terminal, 1).is_some());
    assert_eq!(
        pending(),
        initial_pending,
        "preparing the close leaves the flag alone"
    );

    let gate = ReleaseOnDrop(tests_hook::park_at(
        "before gate checks window close",
        &terminal,
    ));
    let check = scene.enforce();
    assert!(
        gate.0.parks_within(BOUND),
        "the live generation reached the window-close guard"
    );
    assert!(service.window_close_pending());
    drop(gate);
    tokio::time::timeout(BOUND, check).await.unwrap().unwrap();
    assert_eq!(
        pending(),
        initial_pending,
        "ADE-1167 migration B1: a gate check during a pending close must preserve gate_pending"
    );

    ok(&scene.owner.req("core.cancel_window_close", json!({})).await);
    assert!(!service.window_close_pending());
    assert_eq!(first_end(&scene), None);
    assert_eq!(
        pending(),
        initial_pending,
        "cancelling leaves the same live flag"
    );
    assert_no_launch(&scene.core);

    if initial_pending {
        scene.pair.first.reading(&scene.core, 20, scene.reset);
    }
    // Submit the draft and report its completed turn. The fixture has parked turn gate checks.
    terminal_call(&mut typing, "terminal.input", input("DQ==")).await;
    // Claude ignores idle reports in the first five seconds after input.
    service.pty.age_last_write(&terminal, 6_000);
    scene
        .role
        .reports("UserPromptSubmit", json!({"prompt":"Draft"}))
        .await;
    scene.role.reports("Stop", json!({})).await;
    idle(
        &scene.core,
        &mut scene.role.peer,
        &scene.role.terminal,
        &scene.role.launch,
    )
    .await;

    if initial_pending {
        assert!(
            pending(),
            "the pending stop still needs its next gate check"
        );
        tokio::time::timeout(BOUND, scene.enforce())
            .await
            .unwrap()
            .unwrap();
    }
    assert!(!pending(), "the idle worker is ready for dispatch");

    let created = scene
        .owner
        .mutation(
            "task.create",
            json!({"project_id": scene.pair.project, "kind":"routine", "title":"Count the rows"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"]["id"];
    let dispatched = scene
        .owner
        .mutation(
            "task.dispatch",
            json!({"task_id": task, "to":{"kind":"role","role_id":scene.role.id},
            "purpose":"work", "note":BRIEF}),
            Uuid::now_v7(),
        )
        .await;
    let queued = &ok(&dispatched)["queued_dispatch"];
    assert!(queued["op_id"].is_string(), "{dispatched}");
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the queued task wakes the worker");
    assert_resume(&launch, &scene.pair.first, &scene.role.launch);
    assert!(launch.args.last().unwrap().contains(BRIEF));
    wait("the queued task starts generation 2", || {
        terminal_generation(&scene.core, &scene.role.terminal, 2)
    })
    .await;
    let detail = scene
        .owner
        .req("task.get", json!({"task":{"task_id":task}}))
        .await;
    let task = &ok(&detail)["task"];
    assert_eq!(
        task["queued_dispatches"][0]["op_id"], queued["op_id"],
        "{detail}"
    );
    assert_eq!(
        task["queued_dispatches"][0]["state"], "admitted",
        "{detail}"
    );
    assert_eq!(
        task["holder"]["holder"]["role_id"], scene.role.id,
        "{detail}"
    );
    assert!(scene.moves().is_empty());
}

fn captured(scene: &Scene) -> Option<RestoreList> {
    store(&scene.core).lock().unwrap().restore_list().unwrap()
}

#[track_caller]
fn assert_close_skipped(scene: &Scene, prepared: &Value) {
    let answer = ok(prepared);
    assert_eq!(answer["failures"], json!([]), "{prepared}");
    assert_eq!(answer["stopped"], json!([]), "{prepared}");
    let list = captured(scene).unwrap();
    assert!(list.committed);
    assert!(list.tabs.iter().any(|tab| tab == scene.id()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_prepared_close_leaves_the_retained_gate_end_to_move_once() {
    let mut scene = Scene::new().await;
    let monitor = retain_gate_end(&mut scene).await;
    let prepared = prepare_close(&mut scene.owner).await;
    let list = captured(&scene);
    drop(monitor);
    let list = list.expect("the window close saved its restore list");
    assert!(
        list.roles.is_empty(),
        "ADE-1167 B3: the prepared close must not capture the agent whose end is owed: {list:?}"
    );
    assert_close_skipped(&scene, &prepared);
    wait(
        "the monitor stores the end while the close is pending",
        || first_end(&scene),
    )
    .await;
    scene.gate_ended_source("project_threshold");
    assert!(
        scene.moves().is_empty(),
        "the prepared close still holds moves"
    );
    assert_no_launch(&scene.core);

    ok(&scene.owner.req("core.cancel_window_close", json!({})).await);
    let (_, peer) = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    let moved = scene.moves();
    assert_eq!(moved.len(), 1);
    drop(peer);

    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), moved);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn window_close_skips_a_retained_end_taken_for_retry_and_restart_moves_once() {
    let mut scene = Scene::new().await;
    let monitor = retain_gate_end(&mut scene).await;
    let retry = ReleaseOnDrop(tests_hook::park_at(AFTER_TAKE, scene.id()));
    drop(monitor);
    assert!(
        retry.0.parks_within(BOUND),
        "the monitor did not take the retained end"
    );
    assert_eq!(
        first_end(&scene),
        None,
        "the retry has yet to write the end"
    );

    let mut window = scene.core.owner().await;
    let close = tokio::spawn(async move {
        let prepared = prepare_close(&mut window).await;
        (window, prepared)
    });
    // Admission saves capture's result before it waits on any agent. The retry still owns the
    // lifecycle fence and has taken the Ending out of the slot, with the store lock free.
    let list = wait(
        "window-close capture while the monitor holds the end",
        || captured(&scene),
    )
    .await;
    let before_commit = first_end(&scene);
    drop(retry);
    let (window, prepared) = close.await.unwrap();
    assert_eq!(before_commit, None);
    assert!(
        list.roles.is_empty(),
        "ADE-1167 B3: capture must skip the agent while its retained end is in the retry writer: {list:?}"
    );
    assert_close_skipped(&scene, &prepared);
    wait("the retry stores the gate end", || first_end(&scene)).await;
    scene.gate_ended_source("project_threshold");
    assert!(
        scene.moves().is_empty(),
        "the prepared close still holds moves"
    );
    assert_no_launch(&scene.core);

    scene.restart().await;
    drop(window);
    let (_, peer) = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    let moved = scene.moves();
    assert_eq!(moved.len(), 1);
    drop(peer);

    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), moved);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn window_close_skips_a_retained_end_before_retry_and_restart_moves_once() {
    let mut scene = Scene::new().await;
    let monitor = retain_gate_end(&mut scene).await;
    let prepared = prepare_close(&mut scene.owner).await;
    let list = captured(&scene);
    let before_retry = first_end(&scene);
    drop(monitor);

    let list = list.expect("the window close saved its restore list");
    assert!(
        list.roles.is_empty(),
        "ADE-1167 B3: capture must skip the agent before the monitor takes its retained end: {list:?}"
    );
    assert_eq!(
        before_retry, None,
        "the close must leave the retained end owed"
    );
    assert_close_skipped(&scene, &prepared);
    wait("the monitor stores the gate end before restart", || {
        first_end(&scene)
    })
    .await;
    scene.gate_ended_source("project_threshold");
    assert!(
        scene.moves().is_empty(),
        "the prepared close still holds moves"
    );
    assert_no_launch(&scene.core);

    scene.restart().await;
    let (_, peer) = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    let moved = scene.moves();
    assert_eq!(moved.len(), 1);
    drop(peer);

    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), moved);
}
