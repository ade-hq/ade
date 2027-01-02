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

const BOUND_BRIEF: &str = "Count the rows that came in at the bound";
const SAME_MAKER_WHY: &str = "No other maker has an account here";

/// What the lead gives the worker.
#[derive(Clone, Copy)]
enum Gives {
    Work,
    /// ADE-1247: a review of what another agent of the worker's maker handed in, in a project
    /// whose step is careful. The exception for the same maker needs the person's yes.
    SameMakerReview,
}

/// ADE-1143: a task that a lead gives to the idle worker of the first account. A person's own
/// dispatch is not held at the start bound, so the giver here is an agent.
struct QueuedTask {
    scene: Scene,
    /// Answers the queue's own questions where the project waits. A moving project keeps the
    /// stored readings alone, so nothing tells the other account's room anew.
    vendor: Option<Arc<Vendor>>,
    task: Value,
    op: Value,
}

impl QueuedTask {
    /// The worker rests after one turn while its account reads `used` percent of the window that
    /// ends at the scene's reset. The other account keeps its room. Nothing proves that the
    /// vendor charges no extra on the worker's account.
    async fn given(moves: bool, used: u8) -> Self {
        Self::given_with(moves, used, false).await
    }

    /// With `proved_off` Claude itself says in a fresh reading that extra usage is off on the
    /// worker's account, which lifts the default start bound to the vendor's stop.
    async fn given_with(moves: bool, used: u8, proved_off: bool) -> Self {
        Self::prepared_with((moves, used, proved_off), "", |_| ())
            .await
            .0
    }

    /// `before` sets its hooks on the scene ahead of the task, which the queue takes at once.
    /// `config` adds its lines to the core's settings.
    async fn prepared_with<T>(
        figures: (bool, u8, bool),
        config: &str,
        before: impl FnOnce(&Scene) -> T,
    ) -> (Self, T) {
        Self::prepared_for(figures, config, false, before).await
    }

    /// With `recovers` the worker goes on by itself after a reset. It is told so while it stands
    /// idle, ahead of the hooks and the task: a gate that a hook holds keeps the project's order
    /// of its roles, which this setting waits for.
    async fn prepared_for<T>(
        figures: (bool, u8, bool),
        config: &str,
        recovers: bool,
        before: impl FnOnce(&Scene) -> T,
    ) -> (Self, T) {
        let work = Gives::Work;
        Self::prepared_by(
            figures,
            config,
            recovers,
            work,
            |_| (),
            |scene, _| before(scene),
        )
        .await
    }

    /// `client` may put another double of the client in before the worker starts. `before` is
    /// given the task as well, which exists then and is not yet handed out. `gives` is what the
    /// lead hands to the worker.
    async fn prepared_by<T>(
        (moves, used, proved_off): (bool, u8, bool),
        config: &str,
        recovers: bool,
        gives: Gives,
        client: impl FnOnce(&mut Core),
        before: impl FnOnce(&Scene, &Value) -> T,
    ) -> (Self, T) {
        // A minute of the queue lasts 600 ms here.
        let reads = if proved_off {
            "reading_min_interval_ms = 1\n"
        } else {
            ""
        };
        let mut core = looks_often(&format!("recovery_retry_ms = 100\n{reads}{config}"));
        let vendor = (!moves).then(|| with_readings(&mut core));
        client(&mut core);
        if proved_off {
            // The updated client from before the first launch, as `with_extra_usage` has it.
            let vendor = vendor.as_ref().expect("a project that waits");
            vendor.updated.store(true, Ordering::SeqCst);
        }
        let mut scene = Scene::with_core(core).await;
        if let Some(vendor) = &vendor {
            vendor.says(20, scene.reset);
        }
        if !moves {
            scene.automatic(false);
        }
        let (_, lead) = scene
            .core
            .launch(
                &mut scene.owner,
                &scene.pair.project,
                &scene.pair.second.id,
                "lead",
                "lead",
            )
            .await;
        let (mut lead, welcome) = scene.core.capability(&lead).await;
        assert_eq!(welcome["principal"]["kind"], "role");
        // The author of the work that a review looks at starts as the lead does, on the account
        // that keeps its room.
        let author = match gives {
            Gives::Work => None,
            Gives::SameMakerReview => {
                let project = &scene.pair.project;
                let second = &scene.pair.second.id;
                let (author, launch) = (scene.core)
                    .launch(&mut scene.owner, project, second, "author", "worker")
                    .await;
                Some((author, scene.core.capability(&launch).await.0))
            }
        };
        scene
            .role
            .reports("UserPromptSubmit", json!({"prompt":"Count"}))
            .await;
        scene.role.reports("Stop", json!({})).await;
        if let Some(vendor) = &vendor {
            // A question of the queue's own gets the same figures as the stored reading.
            vendor.says(used, scene.reset);
        }
        scene.at_ceiling(used).await;
        if proved_off {
            let vendor = vendor.as_ref().expect("a project that waits");
            // The client's full reply carries the charge switch beside the same window.
            *vendor.charge_windows.lock().unwrap() = Some((used.into(), scene.reset));
            let first = &scene.pair.first;
            vendor
                .extra_usage
                .lock()
                .unwrap()
                .insert(first.home.clone(), false);
            // The worker's session lives on this account, where a person's reading request is
            // answered from the stored reading. A start asks the client beside the session.
            let before = vendor.asked_of(first);
            let service = scene.core.service();
            let id = first.id.clone();
            tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).unwrap())
                .await
                .unwrap();
            assert!(vendor.asked_of(first) > before);
            let listed = scene.owner.req("account.list", json!({})).await;
            let row = ok(&listed)["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == scene.pair.first.id)
                .unwrap();
            assert!(
                row["limits"]["windows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|window| {
                        window["name"] == "five_hour"
                            && window["used_percent"].as_f64() == Some(f64::from(used))
                    }),
                "{row}"
            );
        }
        assert_eq!(
            Self::extra_usage_proved_off(&scene),
            proved_off,
            "the scene's proof that the vendor charges no extra"
        );

        if recovers {
            let saved = store(&scene.core)
                .lock()
                .unwrap()
                .recovery_policy(scene.role_id())
                .unwrap();
            let policy = json!({"role_id": scene.role.id, "on_reboot": false, "on_crash": false,
                "on_reset": true, "authority": "ade",
                "expect_revision": saved.map_or(0, |policy| policy.revision)});
            ok(&scene.owner.req("role.recovery.set", policy).await);
        }
        let created = lead
            .mutation(
                "task.create",
                json!({"project_id": scene.pair.project, "kind":"research", "title":"Count the rows"}),
                Uuid::now_v7(),
            )
            .await;
        let task = ok(&created)["task"]["id"].clone();
        let mut handed = json!({"task_id": task, "to":{"kind":"role","role_id":scene.role.id},
            "purpose":"work", "note":BOUND_BRIEF});
        if let Some((author, mut author_peer)) = author {
            let work = json!({"task_id": task, "purpose":"work",
                "to":{"kind":"role","role_id":author["role"]["id"]}});
            let assigned = lead.mutation("task.dispatch", work, Uuid::now_v7()).await;
            assert!(ok(&assigned)["assignment_id"].is_string(), "{assigned}");
            let report = json!({"task_id": task, "result":"ready", "summary":"Ready",
                "report":"The rows are counted"});
            ok(&author_peer
                .mutation("task.return", report, Uuid::now_v7())
                .await);
            let careful = json!({"step":"careful","by":{"kind":"owner"},"at":timestamp(now())});
            (scene.core.db())
                .execute("UPDATE projects SET strictness = ?1", [careful.to_string()])
                .unwrap();
            handed["purpose"] = json!("review");
            handed["same_maker"] = json!({"why": SAME_MAKER_WHY});
        }
        let hooks = before(&scene, &task);
        let given = lead.mutation("task.dispatch", handed, Uuid::now_v7()).await;
        let op = given["result"]["queued_dispatch"]["op_id"].clone();
        assert!(op.is_string(), "the task did not enter the queue: {given}");
        let queued = Self {
            scene,
            vendor,
            task,
            op,
        };
        (queued, hooks)
    }

    /// Whether the vendor's own fresh answer proves extra usage off on the worker's account.
    fn extra_usage_proved_off(scene: &Scene) -> bool {
        let row = store(&scene.core)
            .lock()
            .unwrap()
            .account(&scene.pair.first.id)
            .unwrap()
            .unwrap();
        row.vendor_off(now()).is_some()
    }

    async fn entry(&mut self) -> Value {
        let detail = self
            .scene
            .owner
            .req("task.get", json!({"task":{"task_id":self.task}}))
            .await;
        let entry = ok(&detail)["task"]["queued_dispatches"][0].clone();
        assert_eq!(entry["op_id"], self.op, "{detail}");
        entry
    }

    /// The task stays in the queue and says for what: the refusal of the start, with the account,
    /// the bound that held and the reset. Nothing starts meanwhile, and the worker lives on.
    async fn waits_at(&mut self, bound: u8) {
        let entry = self.says_what_it_waits_for().await;
        self.holds(&entry, bound);
        assert!(self.scene.moves().is_empty());
        assert_no_launch(&self.scene.core);
        // No stop at the gate here: the queue shows the reason, and the idle worker stays.
        assert_eq!(self.scene.generations(), [1]);
        assert!(
            terminal_generation(&self.scene.core, &self.scene.role.terminal, 1).is_some(),
            "the idle worker was stopped: {entry}"
        );
    }

    /// The same wait for a worker that the gate has stopped at the project's threshold: its
    /// generation has ended with no survivors, and nothing was moved, started or handed out.
    async fn waits_stopped_at_threshold(&mut self, bound: u8) {
        let entry = self.says_what_it_waits_for().await;
        self.holds(&entry, bound);
        assert!(self.scene.moves().is_empty());
        assert_no_launch(&self.scene.core);
        assert_eq!(self.scene.generations(), [1]);
        self.scene.gate_ended_source("project_threshold");
    }

    /// The queued entry, once the queue has written on it what it waits for.
    async fn says_what_it_waits_for(&mut self) -> Value {
        let began = Instant::now();
        loop {
            if let Ok(launch) = self.scene.core.launches.try_recv() {
                panic!(
                    "the task began a turn where the project waits: {:?}",
                    launch.args
                );
            }
            let entry = self.entry().await;
            assert_eq!(
                entry["state"], "queued",
                "the task must wait for room in the queue: {entry}"
            );
            if entry["error"].is_object() {
                return entry;
            }
            assert!(
                began.elapsed() < BOUND,
                "the queue never said what the task waits for: {entry}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// What the queue says of a task it keeps: the worker's account, the bound that held and the
    /// reset. It was handed to nobody, and nobody is asked.
    fn holds(&self, entry: &Value, bound: u8) {
        assert!(entry["reason"].is_null(), "{entry}");
        assert!(entry.get("assignment_id").is_none(), "{entry}");
        assert_eq!(entry["error"]["code"], "account_unusable", "{entry}");
        let details = &entry["error"]["details"];
        assert_eq!(details["account_id"], self.scene.pair.first.id, "{entry}");
        assert_eq!(details["limit_percent"], bound, "{entry}");
        assert_eq!(details["percent"], bound, "{entry}");
        assert_eq!(details["window"], "five_hour", "{entry}");
        assert_eq!(details["resets_at"], timestamp(self.scene.reset), "{entry}");
        for offer in ["confirm_full_limit", "confirm_unknown_limit"] {
            assert!(details[offer].is_null(), "nobody is asked here: {entry}");
        }
    }

    /// The queue moves the idle worker first. The gate stops it at the start bound, and the move
    /// takes its session up on the other account without a word. Nothing has answered there yet.
    async fn moved_silently(&self) -> Launch {
        let scene = &self.scene;
        let launch = scene
            .core
            .launches
            .recv_timeout(BOUND)
            .expect("the move starts the worker on the other account");
        assert_resume(&launch, &scene.pair.second, &scene.role.launch);
        assert!(
            !launch.args.iter().any(|arg| arg.contains(BOUND_BRIEF)),
            "the move's own launch carries the brief: {:?}",
            launch.args
        );
        scene.gate_ended_source("start_bound");
        let moved = json!({"id": scene.role.terminal["id"], "generation": 2});
        let state = wait("the moved adapter", || adapter(&scene.core, &moved)).await;
        assert_eq!(state["prompt_passed"], false, "{:?}", launch.args);
        launch
    }

    /// The brief takes up the moved worker's session on the account it was moved to.
    async fn brief_starts(&self, generation: u64) {
        let scene = &self.scene;
        let launch = scene
            .core
            .launches
            .recv_timeout(BOUND)
            .expect("the brief never started the moved worker");
        assert_resume(&launch, &scene.pair.second, &scene.role.launch);
        assert!(
            launch.args.last().unwrap().contains(BOUND_BRIEF),
            "{:?}",
            launch.args
        );
        wait("the generation of the brief", || {
            terminal_generation(&scene.core, &scene.role.terminal, generation)
        })
        .await;
    }

    /// The start that the queue makes for the task by itself. Nobody is asked for it.
    async fn starts(&mut self) -> Launch {
        let began = Instant::now();
        loop {
            if let Ok(launch) = self.scene.core.launches.try_recv() {
                return launch;
            }
            let project = json!({"project_id": self.scene.pair.project});
            let list = self.scene.owner.req("control.approval.list", project).await;
            let asked = ok(&list)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch");
            assert!(asked.is_none(), "the person is asked for the task: {list}");
            assert!(began.elapsed() < BOUND, "the task never started");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The other account's room is gone between the queue's look for it and the gate's stop. The
    /// worker is stopped at the start bound with nowhere to go, and the task keeps its place with
    /// the limit and its time.
    async fn stopped_without_room() -> Self {
        Self::stopped_without_room_and(false).await
    }

    /// `recovers`: the worker goes on by itself after a reset, switched on before the stop.
    async fn stopped_without_room_and(recovers: bool) -> Self {
        let queued = Self::stopped_without_room_with(recovers, |_| ()).await;
        let scene = &queued.scene;
        let service = scene.core.service();
        let role = scene.role.id.as_str().unwrap();
        let db = store(&scene.core);
        wait("the automatic move to give up the stop", || {
            let db = db.lock().unwrap();
            (!crate::supervisor::duty::moving_after_stop(&service, &db, role, scene.id()).unwrap())
                .then_some(())
        })
        .await;
        queued
    }

    /// `client` may put another double of the client in before the worker starts.
    async fn stopped_without_room_with(recovers: bool, client: impl FnOnce(&mut Core)) -> Self {
        Self::stopped_without_room_given(recovers, Gives::Work, client).await
    }

    /// `gives` is what the lead hands to the worker.
    async fn stopped_without_room_given(
        recovers: bool,
        gives: Gives,
        client: impl FnOnce(&mut Core),
    ) -> Self {
        let parked =
            |scene: &Scene, _: &Value| tests_hook::park_at("after gate reserves end", scene.id());
        let (mut queued, stopping) =
            Self::prepared_by((true, 98, false), "", recovers, gives, client, parked).await;
        assert!(
            stopping.parks_within(BOUND),
            "the gate never chose to stop the idle worker"
        );
        let scene = &queued.scene;
        scene.pair.second.reading(&scene.core, 100, scene.reset);
        stopping.open();
        wait("the stop at the start bound", || {
            let stopped = store(&scene.core)
                .lock()
                .unwrap()
                .generation(scene.id(), 1)
                .unwrap()?;
            stopped.ended_at.map(|_| ())
        })
        .await;
        scene.gate_ended_source("start_bound");
        let stop =
            adapter(&scene.core, &scene.role.terminal).unwrap()["binding"]["gate_stop"].clone();
        assert_eq!(stop["limit_percent"], 98, "{stop}");
        assert_eq!(stop["percent"], 98, "{stop}");
        assert_eq!(stop["window"], "five_hour", "{stop}");
        assert_eq!(stop["resets_at"], timestamp(scene.reset), "{stop}");
        queued.waits_stopped().await;
        queued
    }

    /// The task waits in the queue for the stopped worker, with the limit and its time. No move
    /// was made and nothing starts.
    async fn waits_stopped(&mut self) {
        let entry = self.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        self.holds(&entry, 98);
        let scene = &self.scene;
        let moved = scene.moves();
        assert!(
            moved.iter().all(|one| one.state != MoveState::Done),
            "{moved:?}"
        );
        assert_no_launch(&scene.core);
        assert_eq!(scene.generations(), [1]);
    }

    /// A newer reading of the worker's own account shows room, and the task starts the stopped
    /// worker there with the brief, once.
    async fn goes_out_on_its_own_account(&mut self) {
        let scene = &self.scene;
        scene.pair.first.reading(&scene.core, 20, scene.reset);
        let launch = self.starts().await;
        let scene = &self.scene;
        assert_resume(&launch, &scene.pair.first, &scene.role.launch);
        assert!(
            launch.args.last().unwrap().contains(BOUND_BRIEF),
            "{:?}",
            launch.args
        );
        self.admitted_once().await;
        assert_eq!(self.scene.generations(), [1, 2]);
    }

    /// One move of adehq's own took the worker to the other account.
    fn moved_once(&self) {
        let moved = self.scene.moves();
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert_eq!(moved[0].state, MoveState::Done, "{moved:?}");
        assert!(moved[0].op_id.is_none(), "{moved:?}");
        assert_eq!(moved[0].to_account_id, self.scene.pair.second.id);
    }

    /// A newer reading of the same account shows room, and the task goes out there by itself, once.
    async fn goes_out_once_with_room(&mut self) {
        let scene = &self.scene;
        let vendor = self.vendor.as_ref().expect("a project that waits");
        vendor.says(20, scene.reset);
        scene.pair.first.reading(&scene.core, 20, scene.reset);
        let launch = scene
            .core
            .launches
            .recv_timeout(BOUND)
            .expect("the task waits on after a reading with room");
        assert_resume(&launch, &scene.pair.first, &scene.role.launch);
        assert!(
            launch.args.last().unwrap().contains(BOUND_BRIEF),
            "{:?}",
            launch.args
        );
        wait("the waiting task starts generation 2", || {
            terminal_generation(&scene.core, &scene.role.terminal, 2)
        })
        .await;
        self.admitted_once().await;
        assert!(self.scene.moves().is_empty());
    }

    /// The queue admitted the task with one assignment, and no second start follows it.
    async fn admitted_once(&mut self) {
        let began = Instant::now();
        let entry = loop {
            let entry = self.entry().await;
            if entry["state"] != "queued" {
                break entry;
            }
            assert!(began.elapsed() < BOUND, "never admitted: {entry}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(entry["state"], "admitted", "{entry}");
        assert!(entry["error"].is_null(), "{entry}");
        let detail = self
            .scene
            .owner
            .req("task.get", json!({"task":{"task_id":self.task}}))
            .await;
        let assignments = ok(&detail)["task"]["assignments"].as_array().unwrap();
        let given = assignments
            .iter()
            .filter(|one| one["id"] == entry["assignment_id"]);
        assert_eq!(given.count(), 1, "{detail}");
        // The lead's own row of `task.create` is no second handing out of the work.
        let work = assignments.iter().filter(|one| one["purpose"] == "work");
        assert_eq!(work.count(), 1, "{detail}");
        // The queue is looked through twice a second.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_no_launch(&self.scene.core);
    }
}

/// ADE-1143: between the start bound and the project's threshold a task from the queue takes the
/// move that the threshold takes, where the project moves and another account has room. The move
/// starts the worker there without a word, and the brief goes out once it has answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_at_the_bound_moves_where_the_project_moves() {
    let mut queued = QueuedTask::given(true, 98).await;
    let first = queued.moved_silently().await;
    // The client says no more than that it took the session up again.
    let peer = arrives(&queued.scene.core, &queued.scene.role, &first).await;
    queued.brief_starts(3).await;
    queued.admitted_once().await;
    queued.moved_once();
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
    drop(peer);
}

/// ADE-1245: the queue has followed the move and read generation 2. A person's own start
/// intervenes before the queue's second look. Only the new generation may take the work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_follows_the_agent_that_started_anew_after_a_silent_move() {
    let mut queued = QueuedTask::given(true, 98).await;
    let moved = queued.moved_silently().await;
    let scene = &mut queued.scene;
    let service = scene.core.service();
    let task = queued.task.as_str().unwrap();
    let gate = ReleaseOnDrop(service.pty.park_between_dispatch_looks(task));
    let _peer = arrives(&scene.core, &scene.role, &moved).await;
    assert!(
        gate.0.parks_within(BOUND),
        "the queue never read the moved worker"
    );
    let entry = store(&scene.core)
        .lock()
        .unwrap()
        .queued_dispatch(queued.op.as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(entry.target_generation, 2);
    assert_eq!(entry.idle_input, Some(0));

    let prompt = "Check the columns first";
    let args = json!({"role_id":scene.role.id,"expect_generation":2,"grace_ms":0,
        "account_id":scene.pair.second.id,"expect_account_id":scene.pair.second.id,
        "session":"resume","prompt":prompt});
    let response = scene
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    let terminal = &ok(&response)["terminal"];
    assert_eq!(terminal["generation"], 3);
    let started = last_launch(&scene.core);
    assert_resume(&started, &scene.pair.second, &moved);
    assert!(started.args.iter().any(|arg| arg.contains(prompt)));
    assert!(!started.args.iter().any(|arg| arg.contains(BOUND_BRIEF)));
    let mut peer = verified_claude(&scene.core, terminal, &started, true).await;
    let turn = json!({"hook_event_name":"UserPromptSubmit","session_id":started.session,
        "prompt":prompt});
    hook(&mut peer, terminal, "UserPromptSubmit", turn).await;
    wait("the new turn", || {
        (adapter(&scene.core, terminal)?["binding"]["state"] == "running").then_some(())
    })
    .await;
    drop(gate);

    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
    assert_eq!(queued.briefs_sent_on().await, 1);
    let entry = queued.entry().await;
    let assignment = entry["assignment_id"].as_str().unwrap();
    let generations = "SELECT generation FROM assignment_generations WHERE assignment_id = ?1";
    let db = queued.scene.core.db();
    let mut rows = db.prepare(generations).unwrap();
    let given = rows
        .query_map([assignment], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(given, [3]);
}

/// ADE-1143: while the moved worker's start is unconfirmed the task stays in the queue, and no
/// letter stands in for it. The person is shown that start. The late answer brings the brief once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_stays_queued_while_the_moved_agents_start_is_unconfirmed() {
    let mut queued = QueuedTask::given(true, 98).await;
    let first = queued.moved_silently().await;
    // The minute of a start passes by its own clock, and the moved client has said nothing.
    let since = now() - 61_000;
    let aged = "UPDATE generations
                SET launch = json_set(launch, '$.adapter.binding.state_since', ?2)
                WHERE terminal_id = ?1 AND n = 2";
    under_lock(&queued.scene.core, || {
        let db = queued.scene.core.db();
        let changed = db.execute(aged, params![queued.scene.id(), timestamp(since)]);
        assert_eq!(changed.unwrap(), 1);
    });
    let began = Instant::now();
    loop {
        let listed = queued
            .scene
            .owner
            .req(
                "terminal.list",
                json!({"project_id": queued.scene.pair.project}),
            )
            .await;
        let tabs = ok(&listed)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == queued.scene.id());
        let tab = tab.unwrap();
        if tab["waits"]["reason"] == "start_unconfirmed" {
            break;
        }
        assert!(
            began.elapsed() < BOUND,
            "the unconfirmed start is not shown: {tab}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let entry = queued.entry().await;
    assert_eq!(entry["state"], "queued", "{entry}");
    queued.holds(&entry, 98);
    assert_no_launch(&queued.scene.core);
    assert_eq!(queued.scene.generations(), [1, 2]);

    let peer = arrives(&queued.scene.core, &queued.scene.role, &first).await;
    queued.brief_starts(3).await;
    queued.admitted_once().await;
    queued.moved_once();
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
    drop(peer);
}

/// ADE-1143: a moved worker that has begun a turn of its own by the time the queue looks gets the
/// task as a letter, once, and the entry is closed. Nothing starts it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_is_a_letter_for_a_moved_agent_that_began_a_turn() {
    // The move waits before its first look at the new generation.
    let (mut queued, check) = QueuedTask::prepared_with((true, 98, false), "", |scene| {
        scene.core.service().pty.park_check_of(scene.id())
    })
    .await;
    let first = queued.moved_silently().await;
    assert!(
        check.parks_within(BOUND),
        "the move never came to look at its new generation"
    );
    let moved = json!({"id": queued.scene.role.terminal["id"], "generation": 2});
    let mut peer = verified_claude(&queued.scene.core, &moved, &first, true).await;
    let prompt = json!({
        "hook_event_name": "UserPromptSubmit", "session_id": first.session,
        "prompt": "Count the columns as well",
    });
    hook(&mut peer, &moved, "UserPromptSubmit", prompt).await;
    wait("the moved worker's own turn", || {
        (adapter(&queued.scene.core, &moved)?["binding"]["state"] == "running").then_some(())
    })
    .await;
    check.open();
    wait("the end of the move", || {
        (move_states(&queued.scene.core, &queued.scene.role.terminal) == ["done"]).then_some(())
    })
    .await;

    queued.admitted_once().await;
    let (mut worker, _) = queued.scene.core.capability(&first).await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": queued.task}))
        .await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    let briefs = letters.iter().filter(|letter| {
        letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BOUND_BRIEF))
    });
    assert_eq!(briefs.count(), 1, "{inbox}");
    queued.moved_once();
    assert_eq!(queued.scene.generations(), [1, 2]);
    drop(peer);
}

/// ADE-1143: the other account's room is gone between the queue's look for it and the gate's stop.
/// The worker is stopped at the start bound with nowhere to go, the task keeps its place with the
/// limit and its time, and it goes out once when the worker's own account has room again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_stays_queued_when_room_is_lost_between_the_look_and_the_stop() {
    let mut queued = QueuedTask::stopped_without_room().await;
    queued.goes_out_on_its_own_account().await;
}

/// ADE-1143: the same stop, and the room comes back on the other account while the worker's own is
/// still at the bound. The project moves, so the queue's next try starts the stopped worker there
/// itself: one start that takes the session up on the second account and carries the brief. It
/// makes no move of its own for that, and nothing starts a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_goes_out_where_the_lost_room_returns_on_the_other_account() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let scene = &queued.scene;
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    // The queue comes back to a held task after 0.6 and then 3 seconds here.
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2]);
    let moved = queued.scene.moves();
    assert!(
        moved.iter().all(|one| one.state != MoveState::Done),
        "{moved:?}"
    );
}

impl QueuedTask {
    /// The account that a person chose for the worker, which their next press goes to.
    fn chosen(&self) -> Option<String> {
        let choice = store(&self.scene.core)
            .lock()
            .unwrap()
            .role_choice(self.scene.role_id())
            .unwrap();
        choice.map(|(_, account)| account)
    }

    /// A person chose the worker's own account for it, as the plan editor and a start on a named
    /// account save it.
    fn chosen_by_a_person(&self) {
        let scene = &self.scene;
        under_lock(&scene.core, || {
            scene
                .core
                .db()
                .execute(
                    "INSERT INTO role_accounts (role_id, client, account_id, chosen_by)
                     VALUES (?1, 'claude_code', ?2, 'person')
                     ON CONFLICT(role_id, client) DO UPDATE SET
                       account_id = excluded.account_id, chosen_by = excluded.chosen_by",
                    params![scene.role_id(), scene.pair.first.id],
                )
                .unwrap();
        });
        assert_eq!(self.chosen().as_ref(), Some(&scene.pair.first.id));
    }

    /// Nothing started and the task keeps its place with the limit of the worker's own account,
    /// through several looks of the queue.
    /// Where a copy of the worker's conversation would lie in the other account's home.
    fn copy_elsewhere(&self) -> std::path::PathBuf {
        let scene = &self.scene;
        let source = transcript(&scene.role.launch);
        assert!(source.is_file(), "the worker has a conversation to copy");
        let relative = source.strip_prefix(&scene.pair.first.home).unwrap();
        scene.pair.second.home.join(relative)
    }

    /// No card asks a person about the task.
    async fn asks_nobody(&mut self) {
        let project = json!({"project_id": self.scene.pair.project});
        let list = self.scene.owner.req("control.approval.list", project).await;
        let asked = ok(&list)["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch");
        assert!(asked.is_none(), "the person is asked for the task: {list}");
    }

    /// One whole try of the held task with what the case has `staged`, from the queue's look at
    /// the task to its next one. Through it no conversation is written into the other account's
    /// home, nobody is asked and nothing starts.
    async fn tries_and_leaves_the_other_account_alone(&mut self, staged: impl FnOnce(&Scene)) {
        let task = self.task.as_str().unwrap().to_owned();
        let service = self.scene.core.service();
        let copied = self.copy_elsewhere();
        let door = service.pty.park_before_dispatch_pass(&task);
        staged(&self.scene);
        assert!(
            door.parks_within(BOUND),
            "the queue stopped trying the held task"
        );
        let next = service.pty.park_before_dispatch_pass(&task);
        door.open();
        // The queue comes back to a held task after nine seconds at most here, and only when the
        // try before has ended.
        let began = Instant::now();
        loop {
            let ended = next.parks_within(Duration::from_millis(50));
            assert!(
                !copied.try_exists().unwrap(),
                "the conversation was written into the other account's home"
            );
            self.asks_nobody().await;
            assert_no_launch(&self.scene.core);
            if ended {
                break;
            }
            assert!(
                began.elapsed() < 2 * BOUND,
                "the queue stopped trying the held task"
            );
        }
        next.open();
    }

    /// The cards of the project, whatever their state.
    async fn cards(&mut self) -> Vec<Value> {
        let project = json!({"project_id": self.scene.pair.project});
        let list = self.scene.owner.req("control.approval.list", project).await;
        ok(&list)["approvals"].as_array().unwrap().clone()
    }

    /// How many letters to the worker carry the brief.
    async fn briefs_sent_on(&mut self) -> usize {
        let scene = &mut self.scene;
        let worker = json!({"kind":"role", "role_id": scene.role.id});
        let mail = scene
            .owner
            .req(
                "mail.list",
                json!({"project_id": scene.pair.project, "holder": worker}),
            )
            .await;
        let letters = ok(&mail)["messages"].as_array().unwrap();
        let carries = |letter: &&Value| {
            letter["text"]
                .as_str()
                .is_some_and(|text| text.contains(BOUND_BRIEF))
        };
        letters.iter().filter(carries).count()
    }

    /// The exceptions for a reviewer of the work's maker that the task has recorded.
    async fn same_maker(&mut self) -> Value {
        let detail = self
            .scene
            .owner
            .req("task.get", json!({"task":{"task_id":self.task}}))
            .await;
        ok(&detail)["task"]["same_maker"].clone()
    }

    /// What a person's yes to the task is bound to: it changes when that yes is used up or
    /// taken back.
    fn approval_revision(&self) -> String {
        let revision = "SELECT approval_revision FROM task_dispatch_queue WHERE op_id = ?1";
        (self.scene.core.db())
            .query_row(revision, [self.op.as_str().unwrap()], |row| row.get(0))
            .unwrap()
    }

    /// Whether the project's yes to a copy onto the other account stands.
    fn copy_approved(&self) -> bool {
        let scene = &self.scene;
        store(&scene.core)
            .lock()
            .unwrap()
            .allows_claude_copy(&scene.pair.project, &scene.pair.second.id)
            .unwrap()
    }

    async fn stays_held_through(&mut self, looks: Duration) {
        let began = Instant::now();
        while began.elapsed() < looks {
            let entry = self.entry().await;
            assert_eq!(entry["state"], "queued", "{entry}");
            assert_no_launch(&self.scene.core);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.waits_stopped().await;
    }
}

/// ADE-1143: the start on the other account follows the plan also where a person chose the
/// worker's own account, as a move does. Their choice is not rewritten by it: the next press of
/// the person goes to the account they named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_on_the_other_account_keeps_the_account_that_a_person_chose() {
    let mut queued = QueuedTask::stopped_without_room().await;
    queued.chosen_by_a_person();
    let scene = &queued.scene;
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(
        queued.chosen().as_ref(),
        Some(&queued.scene.pair.first.id),
        "the start on the other account rewrote the person's choice"
    );
}

/// ADE-1143: where the project waits, the work of a worker on the account that a person chose
/// waits with the limit and its time although the other account has room, and goes out once on
/// that account when it has room again. The choice stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_waits_on_the_account_that_a_person_chose_where_the_project_waits() {
    let mut queued = QueuedTask::given(false, 98).await;
    queued.chosen_by_a_person();
    queued.waits_at(98).await;
    queued.goes_out_once_with_room().await;
    assert_eq!(
        queued.chosen().as_ref(),
        Some(&queued.scene.pair.first.id),
        "the start rewrote the person's choice"
    );
}

/// ADE-1143: the project has not said yes to a copy of the conversation onto the other account.
/// The task waits with the limit and its time, and the waiting screen asks for that yes. The
/// queue comes back to a held task after ever longer pauses, and an unchanged plan brings no try
/// forward. The person's yes does, once: the brief goes out on the second account well before the
/// next try was due.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_waits_for_the_yes_to_a_copy_and_goes_out_soon_after_it() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let task = queued.task.as_str().unwrap().to_owned();
    let service = queued.scene.core.service();
    let scene = &queued.scene;
    assert_eq!(
        scene
            .core
            .db()
            .execute(
                "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1 AND account_id = ?2",
                params![scene.pair.project, scene.pair.second.id],
            )
            .unwrap(),
        1
    );
    let mut door = service.pty.park_before_dispatch_pass(&task);
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    // The task was held once when it stopped its worker. After two more tries the queue comes
    // back to it every nine seconds here.
    for _ in 0..2 {
        assert!(
            door.parks_within(BOUND),
            "the queue stopped trying the held task"
        );
        let next = service.pty.park_before_dispatch_pass(&task);
        door.open();
        door = next;
    }
    assert!(
        !door.parks_within(Duration::from_millis(2000)),
        "the queue tried the task again ahead of its pause with the plan unchanged"
    );
    queued.waits_stopped().await;
    assert!(
        !queued.copy_elsewhere().try_exists().unwrap(),
        "the conversation was written into the other account's home without the project's yes"
    );

    // The person's yes, as the waiting screen saves it: the accounts that the plan offers for a
    // copy go back as they were read, and no plan goes with them.
    let scene = &queued.scene;
    let features: Vec<_> = (FEATURES.iter().copied())
        .chain(["account_plan", "claude_copy_approval"])
        .collect();
    let mut editor = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await
        .0;
    let project = json!({"project_id": scene.pair.project});
    let read = editor.req("account.plan.get", project).await;
    let saved = ok(&read);
    let eligible = saved["claude_copy_accounts"]["eligible"].clone();
    assert!(
        eligible
            .as_array()
            .is_some_and(|offered| offered.iter().any(|id| id == &json!(scene.pair.second.id))),
        "the plan does not offer the second account for a copy: {saved}"
    );
    let yes = json!({
        "project_id": scene.pair.project,
        "revision": saved["revision"],
        "plan": null,
        "claude_copy_accounts": eligible,
    });
    ok(&editor.req("account.plan.set", yes).await);
    assert!(
        door.parks_within(Duration::from_millis(3000)),
        "the person's yes did not bring the held task forward"
    );
    door.open();
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2]);
}

/// ADE-1143: nothing proves who pays on the other account. The queue starts nobody there, and the
/// task keeps its place with the limit and its time until the worker's own account has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_starts_nobody_on_another_account_whose_payer_is_not_proved() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let scene = &mut queued.scene;
    let charges = json!({"account_id": scene.pair.second.id, "overage": "unknown"});
    ok(&scene.owner.req("account.update", charges).await);
    let second = store(&scene.core)
        .lock()
        .unwrap()
        .account(&scene.pair.second.id)
        .unwrap()
        .unwrap();
    assert!(
        crate::accounts::moves::metered_refusal(&second).is_some(),
        "the scene's account whose payer is not proved"
    );
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    // The queue comes back to a held task after 0.6 and then 3 seconds here.
    queued.stays_held_through(Duration::from_millis(4500)).await;
    queued.goes_out_on_its_own_account().await;
}

/// ADE-1143: somebody signed the other account's client in with a key, outside adehq, so what is
/// stored of that account still says subscription. The client is asked before anything is done
/// there: nothing starts, no conversation is written into that home, no card asks a person to
/// pay, and the task keeps its place with the limit and its time of the worker's own account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_starts_nobody_on_another_account_that_a_key_pays_for() {
    let mut queued = QueuedTask::stopped_without_room().await;
    queued
        .tries_and_leaves_the_other_account_alone(|scene| {
            std::fs::write(scene.pair.second.home.join("auth-method"), "api_key").unwrap();
            scene.pair.second.reading(&scene.core, 20, scene.reset);
        })
        .await;
    queued.waits_stopped().await;
}

/// ADE-1143: the project said yes to a copy onto the other account, and adehq has seen who was
/// signed in there. Then somebody signs that client in to another organization, outside adehq.
/// The client is asked who is signed in before anything is written: the yes was given for the
/// login that was there, so it is gone, and no conversation lies in that home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_is_not_copied_to_an_account_whose_login_changed_after_the_yes() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let scene = &queued.scene;
    let signed_in = scene.pair.second.home.join(CLAUDE_ORGANIZATION_FIXTURE);
    std::fs::write(&signed_in, Uuid::now_v7().to_string()).unwrap();
    let (row, cwd) = {
        let shared = store(&scene.core);
        let store = shared.lock().unwrap();
        let row = store.account(&scene.pair.second.id).unwrap().unwrap();
        let cwd = store.terminal(scene.id()).unwrap().unwrap().cwd_canonical;
        (row, cwd)
    };
    let service = scene.core.service();
    let seen =
        tokio::task::spawn_blocking(move || service.claude_resume_owner(&row, cwd.as_path()))
            .await
            .unwrap();
    assert!(
        seen.is_some(),
        "the other account's client did not say who is signed in"
    );
    assert!(
        queued.copy_approved(),
        "the login that is seen first keeps the project's yes"
    );
    queued
        .tries_and_leaves_the_other_account_alone(|scene| {
            std::fs::write(&signed_in, Uuid::now_v7().to_string()).unwrap();
            scene.pair.second.reading(&scene.core, 20, scene.reset);
        })
        .await;
    assert!(
        !queued.copy_approved(),
        "the project's yes outlived the login that it was given for"
    );
    queued.waits_stopped().await;
}

/// ADE-1143: the worker's own account may charge extra, so a person was asked for the task there
/// and said yes. The room of that account is gone before the start. That yes names the worker's
/// own account: the task is not taken to another one with it. The card stays approved, the task
/// stays bound to it, and no conversation is written into the other account's home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_with_a_yes_for_its_own_account_is_not_taken_to_another() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let scene = &mut queued.scene;
    let charges = json!({"account_id": scene.pair.first.id, "overage": "unknown"});
    ok(&scene.owner.req("account.update", charges).await);
    // Room is back on the worker's own account, and the queue asks a person before it starts.
    scene.pair.first.reading(&scene.core, 20, scene.reset);
    let began = Instant::now();
    let card = loop {
        let asked = (queued.cards().await.into_iter())
            .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch");
        if let Some(card) = asked {
            break card;
        }
        assert_no_launch(&queued.scene.core);
        let entry = queued.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        assert!(
            began.elapsed() < 2 * BOUND,
            "the scene's question about the worker's own account never came: {entry}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let scene = &mut queued.scene;
    assert_eq!(card["reasons"], json!(["overage_account"]), "{card}");
    let terms = &card["subject"]["terms"];
    assert_eq!(terms["account_id"], scene.pair.first.id, "{card}");
    // The room is gone again before the person answers.
    scene.pair.first.reading(&scene.core, 98, scene.reset);
    let yes = json!({"approval_id": card["id"], "decision": "approve"});
    let decided = scene.owner.req("control.approval.decide", yes).await;
    assert_eq!(ok(&decided)["approval"]["state"], "approved", "{decided}");
    let began = Instant::now();
    loop {
        assert_no_launch(&queued.scene.core);
        let entry = queued.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        let details = &entry["error"]["details"];
        if details["account_id"] == queued.scene.pair.first.id && details["limit_percent"] == 98 {
            break;
        }
        assert!(
            began.elapsed() < 2 * BOUND,
            "the scene's task with a yes never waited for room again: {entry}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let bound_to = queued.approval_revision();

    queued
        .tries_and_leaves_the_other_account_alone(|scene| {
            scene.pair.second.reading(&scene.core, 20, scene.reset);
        })
        .await;
    let cards = queued.cards().await;
    let state = (cards.iter())
        .find(|one| one["id"] == card["id"])
        .map(|one| one["state"].clone());
    assert_eq!(
        state,
        Some(json!("approved")),
        "the person's yes for the worker's own account was taken back: {cards:?}"
    );
    assert_eq!(
        queued.approval_revision(),
        bound_to,
        "the task is no longer bound to the person's yes"
    );
    let entry = queued.entry().await;
    assert_eq!(entry["state"], "queued", "{entry}");
    let details = &entry["error"]["details"];
    assert_eq!(details["account_id"], queued.scene.pair.first.id, "{entry}");
    assert_eq!(details["limit_percent"], 98, "{entry}");
    assert_eq!(queued.scene.generations(), [1]);
}

/// ADE-1143: the plan ranks an account of another client ahead of the second Claude account,
/// and both have room. The conversation is one of Claude Code, which no other client can take
/// up: the task goes out on the second Claude account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_goes_out_on_the_next_account_of_the_conversations_own_client() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let scene = &mut queued.scene;
    let codex = fake_codex(&scene.core);
    let other = Account::register(
        &scene.core,
        &mut scene.owner,
        "codex",
        AccountClient::Codex,
        false,
    )
    .await;
    other.catalogue(&["gpt-6.2-sol"]);
    other.reading(&scene.core, 20, scene.reset);
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    let ranked = [
        (&scene.pair.first, None),
        (&other, None),
        (&scene.pair.second, None),
    ];
    plan(&scene.core, &scene.pair.project, &ranked, &[], true);

    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2]);
    assert!(
        codex.try_recv().is_err(),
        "the other client was started for a conversation of Claude Code"
    );
}

/// The fixture's Claude, which asks whose the conversation is when it takes one up in the home of
/// the second account, as the real client does for a conversation that began under another
/// login. It draws the two questions of the client and goes on after the second yes.
#[derive(Default)]
struct AsksWhose {
    /// The first question stands on the screen.
    shown: AtomicBool,
    /// Everything that was typed into a client that asked.
    typed: Mutex<Vec<u8>>,
    /// How often both questions were answered to the end.
    copied: AtomicUsize,
}

impl AsksWhose {
    /// Who the fixture's client says is signed in, where a case names an organization.
    const LOGIN: &str = "claude-fixture@example.invalid";

    fn install(core: &mut Core) -> Arc<Self> {
        let asks = Arc::new(Self::default());
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let double = asks.clone();
        let registrations = claude_answers::Registrations::default();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let home = ctx
                    .environment()
                    .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                    .map(PathBuf::from);
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => {
                        ctx.write_out(b"2.1.357 (Claude Code)\n").unwrap();
                        return;
                    }
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        registrations.status(&ctx);
                        let mut status = json!({"authMethod": "claude.ai",
                            "subscriptionType": "pro", "configDirectory": home});
                        add_claude_organization(&mut status, home.as_deref());
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                        return;
                    }
                    ["mcp", "serve"] => {
                        claude_answers::answer(&ctx);
                        return;
                    }
                    ["--safe-mode", ..] if registrations.open(&ctx) => {
                        claude_answers::answer(&ctx);
                        return;
                    }
                    ["--safe-mode", ..] => {
                        ctx.write_out(b"unreadable\n").unwrap();
                        return;
                    }
                    _ => {}
                }
                let session = args
                    .windows(2)
                    .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                let resumed = args.iter().any(|arg| arg == "--resume");
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: Default::default(),
                })
                .unwrap();
                let elsewhere = home
                    .as_deref()
                    .and_then(Path::file_name)
                    .is_some_and(|folder| folder == "second");
                let login = Self::LOGIN;
                // 0: no question, 1: whose the conversation is, 2: whether to copy it.
                let mut question = 0;
                if resumed && elsewhere {
                    let whose = format!(
                        "\x1b[2J\x1b[HThis session belongs to another account\r\n\
                         Started as before@example.invalid\r\nLogged in as {login}\r\n\
                         Exit Claude Code\r\nChange login\r\n\
                         \u{276f} Copy to {login} and continue\r\n\
                         enter to confirm \u{b7} esc to exit\r\n"
                    );
                    ctx.write_out(whose.as_bytes()).unwrap();
                    double.shown.store(true, Ordering::SeqCst);
                    question = 1;
                }
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(bytes)) => {
                            if resumed && elsewhere {
                                double.typed.lock().unwrap().extend_from_slice(&bytes);
                            }
                            for _ in bytes.iter().filter(|byte| **byte == b'\r') {
                                if question == 1 {
                                    let copy = format!(
                                        "\x1b[2J\x1b[HCopy this session to {login}?\r\n\
                                         Continuing this conversation in a new account shares \
                                         its history,\r\nincluding the files that Claude read, \
                                         with that account.\r\n\u{276f} Continue\r\nGo Back\r\n\
                                         enter to confirm \u{b7} esc to cancel\r\n"
                                    );
                                    ctx.write_out(copy.as_bytes()).unwrap();
                                    question = 2;
                                } else if question == 2 {
                                    ctx.write_out(b"\x1b[2J\x1b[HResumed the conversation\r\n")
                                        .unwrap();
                                    question = 0;
                                    double.copied.fetch_add(1, Ordering::SeqCst);
                                }
                            }
                        }
                        Ok(Event::Tick | Event::Resize(_)) => {}
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                    }
                }
            }),
        );
        asks
    }

    fn typed(&self) -> String {
        String::from_utf8_lossy(&self.typed.lock().unwrap()).into_owned()
    }
}

/// ADE-1143: Claude Code asks whose the conversation is when the task takes the stopped worker to
/// the other account. The project said yes to that copy, and the login there is the one the
/// client names: adehq answers the client's two questions, once. The brief came with the start
/// and is not typed again, and the task is handed out once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_clients_question_about_the_other_account_is_answered_once() {
    let mut asks = None;
    let installs = |core: &mut Core| asks = Some(AsksWhose::install(core));
    let mut queued = QueuedTask::stopped_without_room_with(false, installs).await;
    let asks = asks.expect("the scene's client");
    let scene = &queued.scene;
    let signed_in = scene.pair.second.home.join(CLAUDE_ORGANIZATION_FIXTURE);
    std::fs::write(signed_in, Uuid::now_v7().to_string()).unwrap();
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    let began = Instant::now();
    while asks.copied.load(Ordering::SeqCst) == 0 {
        assert!(
            began.elapsed() < BOUND,
            "the client's question about the other account was never answered: {:?}",
            asks.typed()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Nothing more is typed once the client goes on.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(asks.copied.load(Ordering::SeqCst), 1);
    let typed = asks.typed();
    assert_eq!(
        typed.matches('\r').count(),
        2,
        "the client's two questions take one key each: {typed:?}"
    );
    assert!(
        !typed.contains(BOUND_BRIEF),
        "the brief was typed again after the client's question: {typed:?}"
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2]);
    assert_no_launch(&queued.scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copied_claude_brief_is_taken_even_if_the_first_turn_fails_before_a_tool() {
    use crate::wire::tasks::TaskMailDeliveryState;

    let mut core = looks_often("recovery_retry_ms = 100\n");
    let asks = AsksWhose::install(&mut core);
    let mut scene = Scene::with_core(core).await;
    scene.automatic(true);
    let organization = Uuid::now_v7();
    fs::write(
        scene.pair.second.home.join(CLAUDE_ORGANIZATION_FIXTURE),
        organization.to_string(),
    )
    .unwrap();
    let (_, lead_launch) = scene
        .core
        .launch(
            &mut scene.owner,
            &scene.pair.project,
            &scene.pair.second.id,
            "lead",
            "lead",
        )
        .await;
    let (mut lead, welcome) = scene.core.capability(&lead_launch).await;
    assert_eq!(welcome["principal"]["kind"], "role");
    let (mut worker, _) = scene.core.capability(&scene.role.launch).await;
    scene
        .role
        .reports("UserPromptSubmit", json!({"prompt":"Count"}))
        .await;
    let created = lead
        .mutation(
            "task.create",
            json!({"project_id":scene.pair.project,"kind":"research","title":"Count the rows"}),
            Uuid::now_v7(),
        )
        .await;
    let task = ok(&created)["task"]["id"].clone();
    let to = json!({"kind":"role","role_id":scene.role.id});
    let first = lead
        .mutation(
            "task.dispatch",
            json!({"task_id":task,"purpose":"work","to":to,"note":"First count"}),
            Uuid::now_v7(),
        )
        .await;
    assert!(ok(&first)["assignment_id"].is_string(), "{first}");
    let inbox = worker.req("mail.inbox", json!({"task_id":task})).await;
    assert_eq!(ok(&inbox)["messages"][0]["notice"]["event"], "dispatched");
    ok(&worker
        .mutation(
            "task.return",
            json!({"task_id":task,"result":"ready","summary":"Ready","report":"First count"}),
            Uuid::now_v7(),
        )
        .await);
    scene
        .role
        .reports("Stop", json!({"background_tasks":[]}))
        .await;
    report_idle(
        &mut scene.role.peer,
        &scene.role.terminal,
        &scene.role.launch,
    )
    .await;
    let ended = scene
        .owner
        .req(
            "terminal.wait",
            json!({
                "watch":[{"terminal_id":scene.id(),"generation":1}],"until":["ended"],"wait_ms":5000
            }),
        )
        .await;
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    assert!(
        store(&scene.core)
            .lock()
            .unwrap()
            .return_stop(scene.id(), 1)
            .unwrap()
            .is_some()
    );

    scene.pair.first.reading(&scene.core, 98, scene.reset);
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    let id = Uuid::now_v7();
    let sent = lead
        .mutation(
            "task.dispatch",
            json!({"task_id":task,"purpose":"work","to":to,"note":BOUND_BRIEF}),
            id,
        )
        .await;
    let op = ok(&sent)["queued_dispatch"]["op_id"].clone();
    assert_eq!(op, id.to_string());
    assert_eq!(ok(&sent)["queued_dispatch"]["attempt"], 2);
    let stopped: bool = scene
        .core
        .db()
        .query_row(
            "SELECT idle_input IS NULL FROM task_dispatch_queue WHERE op_id = ?1",
            [op.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stopped);
    let mut queued = QueuedTask {
        scene,
        vendor: None,
        task,
        op,
    };
    let launch = queued.starts().await;
    let detail = crate::ipc::control::tests::return_dispatch::settled(
        &mut queued.scene.owner,
        &queued.task,
        id,
        "admitted",
    )
    .await;
    let entry = queued.entry().await;
    assert_eq!(entry["state"], "admitted");
    assert!(entry["error"].is_null(), "{entry}");
    let assignments = detail["assignments"].as_array().unwrap();
    let given = assignments
        .iter()
        .filter(|one| one["id"] == entry["assignment_id"]);
    assert_eq!(given.count(), 1, "{detail}");
    let work = assignments.iter().filter(|one| one["purpose"] == "work");
    assert_eq!(work.count(), 2, "{detail}");
    // The queue is looked through twice a second.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_no_launch(&queued.scene.core);
    let scene = &mut queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    let prompt = launch.args.last().unwrap();
    assert!(prompt.contains(BOUND_BRIEF));
    wait("both ownership questions answered", || {
        (asks.copied.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    let terminal = json!({"id":scene.id(), "generation":2});
    let mut peer = verified_claude(&scene.core, &terminal, &launch, true).await;
    let notice: String = scene
        .core
        .db()
        .query_row(
            "SELECT id FROM messages WHERE task_id = ?1 AND to_role_id = ?2
         AND json_extract(notice, '$.event') = 'dispatched'
         AND json_extract(notice, '$.assignment_id') = ?3",
            params![
                queued.task.as_str(),
                scene.role_id(),
                entry["assignment_id"].as_str()
            ],
            |row| row.get(0),
        )
        .unwrap();
    let shared = store(&scene.core);
    let letter = || shared.lock().unwrap().mail(&notice).unwrap().unwrap();
    assert_eq!(letter().delivery.state, TaskMailDeliveryState::Delivered);
    assert_eq!(letter().delivery.deliveries, 0);

    let copy = Uuid::now_v7().to_string();
    let path = transcript(&launch).with_file_name(format!("{copy}.jsonl"));
    let owner = json!({"type":"session-owner","organizationUuid":organization});
    let parent = json!({"type":"derived-from","v":1,"sessions":{
        "parent":{"type":"claude_code_session","id":launch.session,"via":"fork"}
    }});
    let user = json!({"type":"user","sessionId":copy,"uuid":Uuid::now_v7(),
        "timestamp":timestamp(now()), "message":{"role":"user","content":prompt}});
    fs::write(&path, format!("{owner}\n{parent}\n{user}\n")).unwrap();
    hook(
        &mut peer,
        &terminal,
        "SessionStart",
        json!({
            "hook_event_name":"SessionStart", "session_id":copy, "source":"resume",
            "transcript_path":path
        }),
    )
    .await;
    let proof = wait_for_launch_evidence(&mut scene.owner, &terminal).await;
    assert_eq!(proof["evidence"], "copied_transcript");
    let copied = adapter(&scene.core, &terminal).unwrap();
    assert_eq!(copied["binding"]["session"]["id"], copy);
    assert_eq!(copied["binding"]["session"]["verification"], "verified");
    hook(
        &mut peer,
        &terminal,
        "StopFailure",
        json!({
            "hook_event_name":"StopFailure", "session_id":copy, "error":"server_error"
        }),
    )
    .await;
    wait("the failed turn of the copy", || {
        let state = adapter(&scene.core, &terminal)?;
        state["turn"]["end"]["at"].as_i64()
    })
    .await;
    assert_eq!(letter().delivery.state, TaskMailDeliveryState::Acked);
    assert_eq!(letter().delivery.deliveries, 1);
    let result = scene
        .owner
        .mutation(
            "agent.stop",
            json!({
                "role_id":scene.role.id, "expect_generation":2, "grace_ms":0
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&result)["terminal"]["state"], "exited");
    assert_eq!(letter().delivery.state, TaskMailDeliveryState::Acked);
    let mail = shared
        .lock()
        .unwrap()
        .role_queued_mail(scene.role_id())
        .unwrap();
    assert!(mail.iter().all(|row| row.id != notice));
}

/// ADE-1143: the other account is of the conversation's own organization, which allows the copy
/// there, but the project has not said yes to it. The task starts the worker there, and the
/// client's question about the other login stays for a person: adehq types nothing into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_clients_question_waits_for_a_person_without_the_projects_yes() {
    let mut asks = None;
    let installs = |core: &mut Core| asks = Some(AsksWhose::install(core));
    let mut queued = QueuedTask::stopped_without_room_with(false, installs).await;
    let asks = asks.expect("the scene's client");
    let scene = &queued.scene;
    let organization = Uuid::now_v7();
    claude_copy_organizations(
        &scene.role.launch,
        &scene.pair.second,
        organization,
        organization,
    );
    let forgotten =
        "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1 AND account_id = ?2";
    let gone = (scene.core.db())
        .execute(forgotten, params![scene.pair.project, scene.pair.second.id])
        .unwrap();
    assert_eq!(gone, 1);
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    let began = Instant::now();
    while !asks.shown.load(Ordering::SeqCst) {
        assert!(
            began.elapsed() < BOUND,
            "the scene's client never asked whose the conversation is"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The core looks at the screen of a tab several times a second.
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(
        asks.typed(),
        "",
        "adehq answered the client's question without the project's yes"
    );
    assert_eq!(asks.copied.load(Ordering::SeqCst), 0);
}

/// ADE-1143: the plan names the other account for the stopped worker, and its room is gone before
/// the start looks at it for the last time. Nothing is started half: the task keeps its place
/// with the limit and its time, and goes out once where there is room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_stays_queued_when_the_other_accounts_room_goes_before_the_start() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let task = queued.task.as_str().unwrap().to_owned();
    let service = queued.scene.core.service();
    let copied = queued.copy_elsewhere();
    let scene = &queued.scene;
    let named = service.pty.park_before_start_elsewhere(&task);
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    assert!(
        named.parks_within(BOUND),
        "the plan was never asked for another account for the stopped worker"
    );
    // Read later than the look that named the account.
    std::thread::sleep(Duration::from_millis(2));
    under_lock(&scene.core, || {
        scene.pair.second.reading(&scene.core, 100, scene.reset);
    });
    named.open();
    queued.stays_held_through(Duration::from_millis(1500)).await;
    assert!(
        !copied.try_exists().unwrap(),
        "the conversation was written into the home of an account without room"
    );
    queued.goes_out_on_its_own_account().await;
}

/// ADE-1143: the plan names the other account for the stopped worker, and a person stops the
/// worker before the start looks at it for the last time. Their word holds: no conversation is
/// written into the other account's home, nothing starts, and the task waits as stopped by the
/// person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_goes_nowhere_when_a_person_stops_the_worker_before_the_start_elsewhere() {
    let mut queued = QueuedTask::stopped_without_room().await;
    let task = queued.task.as_str().unwrap().to_owned();
    let service = queued.scene.core.service();
    let scene = &queued.scene;
    let source = transcript(&scene.role.launch);
    let relative = source.strip_prefix(&scene.pair.first.home).unwrap();
    let copied = scene.pair.second.home.join(relative);
    assert!(source.is_file(), "the source has a conversation to copy");
    assert!(
        !copied.try_exists().unwrap(),
        "the other account has no copy yet"
    );
    let named = service.pty.park_before_start_elsewhere(&task);
    scene.pair.second.reading(&scene.core, 20, scene.reset);
    assert!(
        named.parks_within(BOUND),
        "the plan was never asked for another account for the stopped worker"
    );
    let args = json!({"role_id": scene.role.id, "expect_generation": 1, "grace_ms": 0});
    let stopped = queued
        .scene
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    let _ = ok(&stopped);
    let mark = store(&queued.scene.core)
        .lock()
        .unwrap()
        .person_stop(queued.scene.role_id())
        .unwrap();
    assert!(mark.is_some(), "the person's stop was not kept: {stopped}");
    named.open();
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(1500) {
        let entry = queued.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        assert_eq!(entry["reason"], "stopped_by_person", "{entry}");
        assert_no_launch(&queued.scene.core);
        assert!(
            !copied.try_exists().unwrap(),
            "the conversation was written into the other account's home after the person's stop"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(queued.scene.generations(), [1]);
}

/// ADE-1143: the same stop for a worker that goes on by itself after a reset. Two things may then
/// bring it back, the queue and the recovery, and where room returns on the other account only the
/// recovery does. The brief reaches the worker once: with its start, or after a start that gave it
/// a line. A letter to a worker that was brought back without a word would lie unread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_that_recovers_by_itself_gets_the_brief_once_where_room_returns_elsewhere() {
    let mut queued = QueuedTask::stopped_without_room_and(true).await;
    let scene = &queued.scene;
    // Written later than every look before it, so the recovery's wait sees it.
    std::thread::sleep(Duration::from_millis(2));
    under_lock(&scene.core, || {
        scene.pair.second.reading(&scene.core, 20, scene.reset);
    });
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("nothing started the stopped worker where room returned");
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    let back = json!({"id": scene.role.terminal["id"], "generation": 2});
    let state = wait("the adapter of the worker that is back", || {
        adapter(&scene.core, &back)
    })
    .await;
    assert_eq!(
        state["prompt_passed"], true,
        "the worker was brought back without a word: {:?}",
        launch.args
    );
    let carries = |launch: &Launch| launch.args.iter().any(|arg| arg.contains(BOUND_BRIEF));
    let mut briefs = usize::from(carries(&launch));
    // The client takes the session up again and begins the turn of the line it was started with.
    let mut peer = verified_claude(&scene.core, &back, &launch, true).await;
    let prompt = json!({
        "hook_event_name": "UserPromptSubmit", "session_id": launch.session,
        "prompt": launch.args.last().unwrap(),
    });
    hook(&mut peer, &back, "UserPromptSubmit", prompt).await;

    // Given once: `admitted_once` fails on a refusal, on a second handing out and on a start
    // while this turn runs.
    queued.admitted_once().await;
    let (mut worker, _) = queued.scene.core.capability(&launch).await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": queued.task}))
        .await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    briefs += letters
        .iter()
        .filter(|letter| {
            letter["text"]
                .as_str()
                .is_some_and(|text| text.contains(BOUND_BRIEF))
        })
        .count();
    assert_eq!(
        briefs, 1,
        "the brief must reach the worker once: {:?} {inbox}",
        launch.args
    );
    assert_eq!(queued.scene.generations(), [1, 2]);
    drop(peer);
}

/// ADE-1247: the task that waits for the stopped worker is a review by the maker of the work,
/// which needs the person's yes. The worker's own recovery starts it where room returned, and it
/// is in a turn when the queue looks. A letter would ask nobody, so the review is no letter: it
/// stays queued until the worker stands idle, the queue's own start asks the person, and after the
/// yes that start brings the brief, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_review_by_the_same_maker_is_no_letter_before_the_persons_yes() {
    let review = Gives::SameMakerReview;
    let mut queued = QueuedTask::stopped_without_room_given(true, review, |_| ()).await;
    let scene = &queued.scene;
    // Written later than every look before it, so the recovery's wait sees it.
    std::thread::sleep(Duration::from_millis(2));
    under_lock(&scene.core, || {
        scene.pair.second.reading(&scene.core, 20, scene.reset);
    });
    let started = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("nothing started the stopped worker where room returned");
    assert_resume(&started, &scene.pair.second, &scene.role.launch);
    assert!(
        !started.args.iter().any(|arg| arg.contains(BOUND_BRIEF)),
        "the worker's own start took the review before the yes: {:?}",
        started.args
    );
    let back = json!({"id": scene.role.terminal["id"], "generation": 2});
    // The client takes the session up again and begins the turn of the line it was started with.
    let mut peer = verified_claude(&scene.core, &back, &started, true).await;
    let turn = |event: &str| json!({"hook_event_name": event, "session_id": started.session});
    let mut prompt = turn("UserPromptSubmit");
    prompt["prompt"] = json!(started.args.last().unwrap());
    hook(&mut peer, &back, "UserPromptSubmit", prompt).await;

    // Three looks of the queue, which comes by twice a second.
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(1500) {
        let entry = queued.entry().await;
        assert_eq!(
            entry["state"], "queued",
            "the review went out as a letter before the person's yes: {entry}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(queued.briefs_sent_on().await, 0, "a letter before the yes");
    assert_eq!(queued.same_maker().await, json!([]));
    queued.asks_nobody().await;
    assert_no_launch(&queued.scene.core);

    // The worker ends its turn and stands idle. The queue's start of it asks the person.
    hook(&mut peer, &back, "Stop", turn("Stop")).await;
    idle(&queued.scene.core, &mut peer, &back, &started).await;
    // The card is visible before the queue records why the review is waiting.
    let worker = json!({"kind":"role", "role_id": queued.scene.role.id});
    let began = Instant::now();
    let (card, entry) = loop {
        assert_no_launch(&queued.scene.core);
        let cards = queued.cards().await;
        let asked = cards
            .iter()
            .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch");
        let entry = queued.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        let mail = queued
            .scene
            .owner
            .req(
                "mail.list",
                json!({"project_id": queued.scene.pair.project, "holder": worker}),
            )
            .await;
        assert_eq!(ok(&mail)["messages"], json!([]), "a letter before the yes");
        assert_no_launch(&queued.scene.core);
        assert!(
            began.elapsed() < BOUND,
            "the card and queue reason never appeared together: {cards:?} {entry}"
        );
        if let Some(card) = asked
            && entry["reason"] == "approval_pending"
        {
            break (card.clone(), entry);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(card["reasons"], json!(["strictness"]), "{card}");
    assert_eq!(
        card["subject"]["same_maker"]["why"], SAME_MAKER_WHY,
        "{card}"
    );
    assert_eq!(entry["state"], "queued", "{entry}");
    assert_eq!(entry["reason"], "approval_pending", "{entry}");
    assert_eq!(queued.briefs_sent_on().await, 0, "a letter before the yes");
    assert_eq!(queued.same_maker().await, json!([]));

    let yes = json!({"approval_id": card["id"], "decision": "approve"});
    let decided = queued.scene.owner.req("control.approval.decide", yes).await;
    assert_eq!(ok(&decided)["approval"]["state"], "approved", "{decided}");
    let scene = &queued.scene;
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the review never started the worker after the yes");
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    // One delivery: `admitted_once` fails on a second handing out and on a second start.
    queued.admitted_once().await;
    assert_eq!(queued.same_maker().await[0]["why"], SAME_MAKER_WHY);
    let (mut worker, _) = queued.scene.core.capability(&launch).await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": queued.task}))
        .await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    assert!(
        letters.iter().all(|letter| !letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BOUND_BRIEF))),
        "the brief came as a letter too: {inbox}"
    );
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
    drop(peer);
}

/// ADE-1246: the queue has looked at the waiting task and is about to start its worker, and the
/// worker's recovery starts it first. The queue then finds a later generation of the same worker.
/// That is no refusal of the task: the next look takes the worker as it stands, and the brief
/// reaches it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_is_not_refused_when_recovery_starts_its_worker_before_the_queues_own_start() {
    recovery_starts_the_worker_while_the_queue_is_held(false).await;
}

/// ADE-1246: the same while the queue's start waits between its two looks at the worker, where
/// it waits for the worker's own turn and for the order of the project's starts. The recovery
/// keeps that order for all of its start, so the queue's second look comes right after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_is_not_refused_when_recovery_starts_its_worker_between_the_queues_two_looks() {
    recovery_starts_the_worker_while_the_queue_is_held(true).await;
}

/// `between_the_looks`: the queue's start has looked at the stopped worker once and is held before
/// its second look. Else its pass is held before the first.
async fn recovery_starts_the_worker_while_the_queue_is_held(between_the_looks: bool) {
    let mut queued = QueuedTask::stopped_without_room_and(true).await;
    let task = queued.task.as_str().unwrap().to_owned();
    let scene = &queued.scene;
    let service = scene.core.service();
    // The queue comes back to the held task by its own clock, 9 seconds apart at most here.
    let start = if between_the_looks {
        service.pty.park_between_dispatch_looks(&task)
    } else {
        service.pty.park_before_dispatch_pass(&task)
    };
    assert!(
        start.parks_within(Duration::from_secs(15)),
        "the queue never came back to the held task"
    );
    // Room returns on the other account, where only the recovery takes the worker.
    std::thread::sleep(Duration::from_millis(2));
    under_lock(&scene.core, || {
        scene.pair.second.reading(&scene.core, 20, scene.reset);
    });
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the recovery never started the stopped worker");
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    assert!(
        !launch.args.iter().any(|arg| arg.contains(BOUND_BRIEF)),
        "the queue started the worker although its start is held: {:?}",
        launch.args
    );
    let back = json!({"id": scene.role.terminal["id"], "generation": 2});
    wait("the generation of the recovery", || {
        terminal_generation(&scene.core, &scene.role.terminal, 2)
    })
    .await;
    // The client takes the session up again and begins the turn of the line it was started with.
    let mut peer = verified_claude(&scene.core, &back, &launch, true).await;
    let prompt = json!({
        "hook_event_name": "UserPromptSubmit", "session_id": launch.session,
        "prompt": launch.args.last().unwrap(),
    });
    hook(&mut peer, &back, "UserPromptSubmit", prompt).await;

    // The queue's own start now finds the later generation.
    start.open();
    queued.admitted_once().await;
    let (mut worker, _) = queued.scene.core.capability(&launch).await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": queued.task}))
        .await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    let briefs = letters.iter().filter(|letter| {
        letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BOUND_BRIEF))
    });
    assert_eq!(briefs.count(), 1, "{inbox}");
    assert_eq!(queued.scene.generations(), [1, 2]);
    drop(peer);
}

/// ADE-1246: a task for an idle worker is at its first try, with no hold on it, when the worker's
/// client dies and the recovery after a crash starts the worker again. The queue's try then finds
/// a later generation. The task is not refused and does not wait for ever behind it: the next
/// look takes the worker as it stands, and the brief reaches it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_try_is_not_refused_when_crash_recovery_starts_its_worker_first() {
    use crate::ipc::control::tests::stop_reasons::Mortal;
    // The worker's account has room, so nothing holds the task. The client is the double that
    // `exit` ends with an error.
    let (mut queued, first_try) = QueuedTask::prepared_by(
        (true, 20, false),
        "",
        false,
        Gives::Work,
        |core| drop(Mortal::install(core)),
        |scene, task| {
            let service = scene.core.service();
            service
                .pty
                .park_before_dispatch_pass(task.as_str().unwrap())
        },
    )
    .await;
    assert!(
        first_try.parks_within(BOUND),
        "the queue never came to the first try of the task"
    );
    let entry = queued.entry().await;
    assert_eq!(entry["state"], "queued", "{entry}");
    assert!(entry["error"].is_null(), "{entry}");
    let scene = &mut queued.scene;
    let saved = store(&scene.core)
        .lock()
        .unwrap()
        .recovery_policy(scene.role_id())
        .unwrap();
    let policy = json!({"role_id": scene.role.id, "on_reboot": false, "on_crash": true,
        "on_reset": false, "authority": "ade",
        "expect_revision": saved.map_or(0, |policy| policy.revision)});
    ok(&scene.owner.req("role.recovery.set", policy).await);
    let service = scene.core.service();
    service.pty.test_type(scene.id(), b"exit\r");
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the recovery after a crash never started the worker");
    assert_resume(&launch, &scene.pair.first, &scene.role.launch);
    assert!(
        !launch.args.iter().any(|arg| arg.contains(BOUND_BRIEF)),
        "the queue started the worker although its try is held: {:?}",
        launch.args
    );
    let back = json!({"id": scene.role.terminal["id"], "generation": 2});
    wait("the generation of the recovery", || {
        terminal_generation(&scene.core, &scene.role.terminal, 2)
    })
    .await;
    // The client takes the session up again and is in a turn when the queue looks.
    let mut peer = verified_claude(&scene.core, &back, &launch, true).await;
    let prompt = json!({
        "hook_event_name": "UserPromptSubmit", "session_id": launch.session,
        "prompt": "Count on",
    });
    hook(&mut peer, &back, "UserPromptSubmit", prompt).await;

    // The first try now finds the later generation.
    first_try.open();
    queued.admitted_once().await;
    let (mut worker, _) = queued.scene.core.capability(&launch).await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": queued.task}))
        .await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    let briefs = letters.iter().filter(|letter| {
        letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BOUND_BRIEF))
    });
    assert_eq!(briefs.count(), 1, "{inbox}");
    assert_eq!(queued.scene.generations(), [1, 2]);
    drop(peer);
}

/// ADE-1246: the worker that its recovery started has stopped again before the queue looks. The
/// task is not refused with it. It keeps its place, bound to the stopped worker, and the queue's
/// next due try starts that worker once with the brief, on the account where it last ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_keeps_its_place_when_the_recovered_worker_has_stopped_again() {
    let mut queued = QueuedTask::stopped_without_room_and(true).await;
    let task = queued.task.as_str().unwrap().to_owned();
    let scene = &mut queued.scene;
    let service = scene.core.service();
    let start = service.pty.park_before_dispatch_pass(&task);
    assert!(
        start.parks_within(Duration::from_secs(15)),
        "the queue never came back to the held task"
    );
    std::thread::sleep(Duration::from_millis(2));
    under_lock(&scene.core, || {
        scene.pair.second.reading(&scene.core, 20, scene.reset);
    });
    let recovered = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the recovery never started the stopped worker");
    assert_resume(&recovered, &scene.pair.second, &scene.role.launch);
    let back = json!({"id": scene.role.terminal["id"], "generation": 2});
    wait("the generation of the recovery", || {
        terminal_generation(&scene.core, &scene.role.terminal, 2)
    })
    .await;
    let peer = verified_claude(&scene.core, &back, &recovered, true).await;
    // From here only the queue may start the worker: its recovery is switched off, and then its
    // client ends by itself.
    let saved = store(&scene.core)
        .lock()
        .unwrap()
        .recovery_policy(scene.role_id())
        .unwrap()
        .expect("the policy that was switched on");
    let off = json!({"role_id": scene.role.id, "on_reboot": false, "on_crash": false,
        "on_reset": false, "authority": "ade", "expect_revision": saved.revision});
    ok(&scene.owner.req("role.recovery.set", off).await);
    tests_hook::tree(&service.pty, scene.id())
        .signal(Signal::Terminate)
        .unwrap();
    wait("the end of the recovered worker", || {
        let ended = store(&scene.core)
            .lock()
            .unwrap()
            .generation(scene.id(), 2)
            .unwrap()?;
        ended.ended_at.map(|_| ())
    })
    .await;
    drop(peer);
    assert_no_launch(&scene.core);

    // The queue's own start now finds a later generation that no longer runs.
    start.open();
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(1500) {
        let entry = queued.entry().await;
        assert_ne!(
            entry["state"], "refused",
            "the task was refused with the worker that stopped again: {entry}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &recovered);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
}

/// ADE-1143: the move that the queue made for the task gives up, since the moved worker never
/// answers on the other account. The worker stays stopped. The task is not refused and no letter
/// stands in for it: it keeps its place with the limit and its time, bound to the stopped worker,
/// and the queue's next try starts that worker once with the brief.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_keeps_its_place_when_the_move_for_it_gives_up() {
    // The move waits before its first look at the new generation, which it then gives 300 ms.
    let (mut queued, check) =
        QueuedTask::prepared_with((true, 98, false), "move_confirm_ms = 300\n", |scene| {
            scene.core.service().pty.park_check_of(scene.id())
        })
        .await;
    let first = queued.moved_silently().await;
    assert!(
        check.parks_within(BOUND),
        "the move never came to look at its new generation"
    );
    // The queue's next try at the task waits for the look at it below.
    let task = queued.task.as_str().unwrap().to_owned();
    let service = queued.scene.core.service();
    let retry = service.pty.park_before_dispatch_pass(&task);
    check.open();
    wait("the move to give up", || {
        let moved = queued.scene.moves();
        (moved.len() == 1 && moved[0].state == MoveState::Failed).then_some(moved)
    })
    .await;
    let moved = queued.scene.moves();
    assert!(moved[0].op_id.is_none(), "{moved:?}");
    assert_eq!(
        moved[0].outcome,
        Some(crate::wire::accounts::MoveOutcome::OldLost),
        "{moved:?}"
    );
    assert!(
        retry.parks_within(BOUND),
        "the queue dropped the task of the stopped worker"
    );
    let entry = queued.entry().await;
    assert_eq!(entry["state"], "queued", "{entry}");
    queued.holds(&entry, 98);
    assert_no_launch(&queued.scene.core);
    assert_eq!(queued.scene.generations(), [1, 2]);
    assert!(
        terminal_generation(&queued.scene.core, &queued.scene.role.terminal, 2).is_none(),
        "the worker that nobody confirmed still runs"
    );

    // The conversation was copied to the other account for the move, and the start that the
    // queue makes for a stopped worker takes it up where its last generation was started.
    retry.open();
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.second, &first);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
    // The start is the queue's own: no second move was made for it.
    let moved = queued.scene.moves();
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].state, MoveState::Failed, "{moved:?}");
}

impl QueuedTask {
    /// The move that the queue made for the task has given up, the worker stays stopped, and the
    /// task keeps its place bound to it. The queue's next try waits at the gate that is returned.
    async fn kept_after_the_move_gave_up() -> (Self, Arc<Gate>) {
        let (mut queued, check) =
            Self::prepared_with((true, 98, false), "move_confirm_ms = 300\n", |scene| {
                scene.core.service().pty.park_check_of(scene.id())
            })
            .await;
        queued.moved_silently().await;
        assert!(
            check.parks_within(BOUND),
            "the move never came to look at its new generation"
        );
        let task = queued.task.as_str().unwrap().to_owned();
        let service = queued.scene.core.service();
        let retry = service.pty.park_before_dispatch_pass(&task);
        check.open();
        wait("the move to give up", || {
            let moved = queued.scene.moves();
            (moved.len() == 1 && moved[0].state == MoveState::Failed).then_some(moved)
        })
        .await;
        assert!(
            retry.parks_within(BOUND),
            "the queue dropped the task of the stopped worker"
        );
        let entry = queued.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        queued.holds(&entry, 98);
        assert_no_launch(&queued.scene.core);
        assert_eq!(queued.scene.generations(), [1, 2]);
        (queued, retry)
    }

    /// The queue gave the task back: nothing started, no brief went out, and the one who gave the
    /// task was told once.
    async fn refused_once(&mut self) {
        let began = Instant::now();
        let entry = loop {
            if let Ok(launch) = self.scene.core.launches.try_recv() {
                panic!(
                    "the task started the worker on an account that it may not use: {:?}",
                    launch.args
                );
            }
            let entry = self.entry().await;
            if entry["state"] != "queued" {
                break entry;
            }
            assert!(
                began.elapsed() < BOUND,
                "the task was neither given back nor started: {entry}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(entry["state"], "refused", "{entry}");
        assert!(entry.get("assignment_id").is_none(), "{entry}");
        // The queue is looked through twice a second.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_no_launch(&self.scene.core);
        assert_eq!(self.scene.generations(), [1, 2]);
        let scene = &mut self.scene;
        let detail = scene
            .owner
            .req("task.get", json!({"task":{"task_id":self.task}}))
            .await;
        let assignments = ok(&detail)["task"]["assignments"].as_array().unwrap();
        let work = assignments.iter().filter(|one| one["purpose"] == "work");
        assert_eq!(work.count(), 0, "{detail}");
        let giver = json!({"kind":"role", "role_id": entry["dispatcher"]["role_id"]});
        let mail = scene
            .owner
            .req(
                "mail.list",
                json!({"project_id": scene.pair.project, "holder": giver}),
            )
            .await;
        let told = ok(&mail)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|message| message.get("notice"))
            .filter(|notice| {
                notice["event"] == "dispatch_settled" && notice["queued_dispatch_id"] == self.op
            })
            .count();
        assert_eq!(told, 1, "{mail}");
    }
}

/// ADE-1143: the task kept its place after the move for it gave up, and the account that the move
/// had taken the worker to has left the project's plan since. The queue's own start would take the
/// session up there. It starts nobody: the task is given back, and its giver is told once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_kept_after_a_failed_move_starts_nobody_on_an_account_that_left_the_plan() {
    let (mut queued, retry) = QueuedTask::kept_after_the_move_gave_up().await;
    let scene = &queued.scene;
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&scene.pair.first, None)],
        &[],
        true,
    );
    retry.open();
    queued.refused_once().await;
}

/// ADE-1143: the same where that account stays in the plan and may charge extra by now, which the
/// plan does not let automatic work do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_kept_after_a_failed_move_starts_nobody_on_an_account_that_may_charge_by_now() {
    let (mut queued, retry) = QueuedTask::kept_after_the_move_gave_up().await;
    let scene = &mut queued.scene;
    let charges = json!({"account_id": scene.pair.second.id, "overage": "unknown"});
    ok(&scene.owner.req("account.update", charges).await);
    let second = store(&scene.core)
        .lock()
        .unwrap()
        .account(&scene.pair.second.id)
        .unwrap()
        .unwrap();
    assert!(
        crate::accounts::moves::metered_refusal(&second).is_some(),
        "the scene's account that may charge"
    );
    retry.open();
    queued.refused_once().await;
}

/// ADE-1143: the core ends after the move for the task has started the worker on the other account
/// and before that move is done. The start after it settles the move as interrupted, and nothing
/// of the started worker is left. The task is not given back for that: it keeps its place with the
/// limit and its time, and goes out once where its account has room again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_keeps_its_place_when_the_core_ends_during_the_move_for_it() {
    let mut queued = QueuedTask::given(true, 98).await;
    queued.moved_silently().await;
    let running = queued.scene.moves();
    assert_eq!(running.len(), 1, "{running:?}");
    assert!(running[0].finished_at.is_none(), "{running:?}");
    queued.scene.core.restart();
    // The endpoint binds before the store opens: the owner's hello waits for the start's recovery.
    queued.scene.owner = queued.scene.core.owner().await;
    let moved = queued.scene.moves();
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(moved[0].state, MoveState::Failed, "{moved:?}");
    assert!(moved[0].op_id.is_none(), "{moved:?}");
    assert!(moved[0].outcome.is_none(), "{moved:?}");
    let failure = moved[0]
        .failure
        .as_ref()
        .map(|failure| failure.code.as_str());
    assert_eq!(failure, Some("interrupted"), "{moved:?}");

    // Several looks of the queue, which comes by twice a second.
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(1500) {
        let entry = queued.entry().await;
        assert_eq!(
            entry["state"], "queued",
            "the task was given back after the core ended during its move: {entry}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let entry = queued.entry().await;
    queued.holds(&entry, 98);
    assert_no_launch(&queued.scene.core);
    assert_eq!(queued.scene.generations(), [1, 2]);

    // The interrupted move kept the session on the account it came from, and room returns there.
    let scene = &queued.scene;
    scene.pair.first.reading(&scene.core, 20, scene.reset);
    let launch = queued.starts().await;
    let scene = &queued.scene;
    assert_resume(&launch, &scene.pair.first, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    queued.admitted_once().await;
    assert_eq!(queued.scene.generations(), [1, 2, 3]);
}

/// ADE-1143: an ended worker's tab leaves the limit answer open until the gate settles the stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_bound_shows_no_limit_answer_until_the_gate_settles() {
    let (queued, (stopping, settling)) =
        QueuedTask::prepared_with((true, 98, false), "", |scene| {
            (
                ReleaseOnDrop(tests_hook::park_at("after gate reserves end", scene.id())),
                ReleaseOnDrop(tests_hook::park_at(
                    "before gate settles the stop",
                    scene.id(),
                )),
            )
        })
        .await;
    let scene = &queued.scene;
    assert!(
        stopping.0.parks_within(BOUND),
        "the gate did not stop the worker"
    );
    scene.pair.second.reading(&scene.core, 100, scene.reset);
    drop(stopping);
    assert!(
        settling.0.parks_within(BOUND),
        "the gate did not settle the stop"
    );
    scene.gate_ended_source("start_bound");

    let features: Vec<_> = FEATURES.iter().copied().chain(["limit_goes_on"]).collect();
    let (mut window, welcome) = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await;
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("limit_goes_on")),
        "{welcome}"
    );
    let tab = gate_restart_tab(&mut window, scene).await;
    assert!(tab["limit_goes_on"].is_null(), "{tab}");

    window.keep_events();
    ok(&window
        .req("events.subscribe", json!({"topics": ["terminals"]}))
        .await);
    drop(settling);
    tokio::time::timeout(BOUND, async {
        loop {
            let frame = window.read_frame().await;
            let tab = &frame["data"]["terminal"];
            if frame["name"] == "terminal.updated"
                && tab["id"] == scene.id()
                && tab["limit_goes_on"] == false
            {
                break;
            }
        }
    })
    .await
    .expect("the ended tab must give its limit answer after the gate settles the stop");
}

/// ADE-1143: the tab of a worker stopped at the start bound says that its limit has room only on a
/// positive answer: a reading asked after the stop that measured the window below the bound. A
/// later answer without a window measured nothing and is no room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_at_the_bound_shows_room_only_where_a_later_reading_measures_it() {
    let mut queued = QueuedTask::stopped_without_room().await;
    // The queue's next try at the task waits, so the worker stays stopped while its tab is read.
    let task = queued.task.as_str().unwrap().to_owned();
    let service = queued.scene.core.service();
    let retry = service.pty.park_before_dispatch_pass(&task);
    let scene = &queued.scene;
    let features: Vec<_> = FEATURES.iter().copied().chain(["limit_goes_on"]).collect();
    let (mut window, welcome) = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await;
    let offered = welcome["features"].as_array().unwrap();
    assert!(offered.contains(&json!("limit_goes_on")), "{welcome}");
    let tab = |listed: &Value| {
        ok(listed)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == scene.role.terminal["id"])
            .expect("the worker's tab")
            .clone()
    };
    let project = json!({"project_id": scene.pair.project});
    let stopped = tab(&window.req("terminal.list", project.clone()).await);
    assert_eq!(stopped["limit_goes_on"], false, "{stopped}");
    assert!(
        stopped.get("limit_room").is_none(),
        "the reading that stopped the worker: {stopped}"
    );

    // Asked after the stop, and the vendor gave no window.
    std::thread::sleep(Duration::from_millis(2));
    under_lock(&scene.core, || {
        let at = now();
        let reading = json!({
            "source": "claude_usage_control", "read_at": timestamp(at), "asked_at": at,
            "verdict": "unknown", "windows": [],
        });
        scene
            .core
            .db()
            .execute(
                "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
                params![scene.pair.first.id, reading.to_string(), at],
            )
            .unwrap();
    });
    let unmeasured = tab(&window.req("terminal.list", project.clone()).await);
    assert!(
        unmeasured.get("limit_room").is_none(),
        "a reading without a window measured no room: {unmeasured}"
    );

    // Asked after the stop, and the window stands below the bound.
    std::thread::sleep(Duration::from_millis(2));
    scene.pair.first.reading(&scene.core, 20, scene.reset);
    let measured = tab(&window.req("terminal.list", project).await);
    assert_eq!(measured["limit_room"], true, "{measured}");

    retry.open();
    queued.goes_out_on_its_own_account().await;
}

/// ADE-1143: the start bound holds work that waits in the queue, not an agent that stands idle with
/// nothing to do. At 98 percent such an agent is neither stopped nor moved where the project moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_agent_at_the_bound_without_waiting_work_is_neither_stopped_nor_moved() {
    let mut scene = Scene::new().await;
    scene
        .role
        .reports("UserPromptSubmit", json!({"prompt":"Count"}))
        .await;
    scene.role.reports("Stop", json!({})).await;
    scene.at_ceiling(98).await;
    scene.enforce().await.unwrap();
    let service = scene.core.service();
    let account = GateScope::Account(scene.pair.first.id.clone());
    tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, account))
        .await
        .unwrap();
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
    let state = adapter(&scene.core, &scene.role.terminal).unwrap();
    assert!(state["binding"]["gate_stop"].is_null(), "{state}");
    assert!(
        terminal_generation(&scene.core, &scene.role.terminal, 1).is_some(),
        "the idle worker was stopped"
    );
}

/// ADE-1143: a project that waits, waits. The task stays in the queue with the limit and its time,
/// and goes out on the same account once a newer reading shows room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_at_the_bound_waits_where_the_project_waits() {
    let mut queued = QueuedTask::given(false, 98).await;
    queued.waits_at(98).await;
    queued.goes_out_once_with_room().await;
}

/// ADE-1143: the project's own threshold holds the task in the queue as well. The person chose to
/// wait for the reset, so the task is not refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_at_the_threshold_waits_where_the_project_waits() {
    let mut queued = QueuedTask::given(false, 99).await;
    queued.waits_at(99).await;
    queued.goes_out_once_with_room().await;
}

/// ADE-1143: where Claude proves extra usage off, the default start bound is lifted to the vendor's
/// stop. The task goes out at once on the same account, in a project that waits as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_at_the_bound_goes_out_at_once_where_extra_usage_is_proved_off() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        println!("Claude Code quota probing is unavailable on this platform");
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let mut queued = QueuedTask::given_with(false, 98, true).await;
    let scene = &queued.scene;
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the queued task starts its worker without a wait");
    assert_resume(&launch, &scene.pair.first, &scene.role.launch);
    assert!(
        launch.args.last().unwrap().contains(BOUND_BRIEF),
        "{:?}",
        launch.args
    );
    wait("the queued task starts generation 2", || {
        terminal_generation(&scene.core, &scene.role.terminal, 2)
    })
    .await;
    queued.admitted_once().await;
    assert!(queued.scene.moves().is_empty());
}

/// The places of the queue that answered "changed", as the core traced them.
fn stale_looks(core: &Core) -> Vec<&'static str> {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter_map(|event| match event.stage {
            Stage::Core(place) if place.starts_with("dispatch_queue.changed") => Some(place),
            _ => None,
        })
        .collect()
}

/// ADE-1256: the gate has reserved the idle worker's end and has not finished it. A try that the
/// queue makes in that time refuses nothing: the task waits for the end and then for room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_is_not_refused_while_the_gate_ends_its_idle_worker() {
    let parked = |scene: &Scene, _: &Value| {
        ReleaseOnDrop(tests_hook::park_at("after gate reserves end", scene.id()))
    };
    let (mut queued, stopping) =
        QueuedTask::prepared_by((true, 98, false), "", false, Gives::Work, |_| (), parked).await;
    assert!(
        stopping.0.parks_within(BOUND),
        "the gate never chose to stop the idle worker"
    );
    let service = queued.scene.core.service();
    // One try of the queue's own that begins and ends while the end is reserved.
    let before = ReleaseOnDrop(
        service
            .pty
            .park_before_dispatch_pass(queued.task.as_str().unwrap()),
    );
    assert!(
        before.0.parks_within(BOUND),
        "the queue made no try during the reserved end"
    );
    let after = ReleaseOnDrop(
        service
            .pty
            .park_after_dispatch_pass(queued.op.as_str().unwrap()),
    );
    drop(before);
    assert!(
        after.0.parks_within(BOUND),
        "the try during the reserved end did not finish"
    );
    let entry = queued.entry().await;
    assert_eq!(
        entry["state"],
        "queued",
        "the try during the gate's reserved end refused the task, stale looks {:?}: {entry}",
        stale_looks(&queued.scene.core)
    );
    assert_eq!(queued.scene.generations(), [1]);
    assert_no_launch(&queued.scene.core);

    // The gate goes on, with nowhere to move the worker.
    let scene = &queued.scene;
    scene.pair.second.reading(&scene.core, 100, scene.reset);
    drop(after);
    drop(stopping);
    wait("the stop at the start bound", || {
        let stopped = store(&scene.core)
            .lock()
            .unwrap()
            .generation(scene.id(), 1)
            .unwrap()?;
        stopped.ended_at.map(|_| ())
    })
    .await;
    scene.gate_ended_source("start_bound");
    queued.waits_stopped().await;
    queued.goes_out_on_its_own_account().await;
}

/// ADE-1256: the idle worker begins a turn between the queue's two looks at it. Nothing is
/// refused, no second start follows, and the brief reaches that turn as one letter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_is_not_refused_when_its_worker_begins_a_turn_between_the_looks() {
    let (mut queued, looks) = QueuedTask::prepared_by(
        (true, 20, false),
        "",
        false,
        Gives::Work,
        |_| (),
        |scene, task| {
            let service = scene.core.service();
            ReleaseOnDrop(
                service
                    .pty
                    .park_between_dispatch_looks(task.as_str().unwrap()),
            )
        },
    )
    .await;
    assert!(
        looks.0.parks_within(BOUND),
        "the queue never took its first look at the idle worker"
    );
    let service = queued.scene.core.service();
    let after = ReleaseOnDrop(
        service
            .pty
            .park_after_dispatch_pass(queued.op.as_str().unwrap()),
    );
    queued
        .scene
        .role
        .reports("UserPromptSubmit", json!({"prompt":"Count on"}))
        .await;
    drop(looks);
    assert!(
        after.0.parks_within(BOUND),
        "the try that met the turn did not finish"
    );
    let entry = queued.entry().await;
    assert_ne!(
        entry["state"],
        "refused",
        "a turn between the two looks refused the task, stale looks {:?}: {entry}",
        stale_looks(&queued.scene.core)
    );
    drop(after);
    queued.admitted_once().await;
    let (mut worker, _) = queued
        .scene
        .core
        .capability(&queued.scene.role.launch)
        .await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": queued.task}))
        .await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    let briefs = letters.iter().filter(|letter| {
        letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BOUND_BRIEF))
    });
    assert_eq!(briefs.count(), 1, "{inbox}");
    assert_eq!(queued.scene.generations(), [1]);
}

/// ADE-1256: the idle worker is in a turn, so the queue prepares a letter for it, and the gate
/// stops that worker before the letter's last look. No letter goes to the ended agent and the
/// task is not refused: it waits for room and starts the worker once, with the brief.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_letter_is_not_sent_when_its_worker_is_stopped_before_the_last_look() {
    let parked = |scene: &Scene, task: &Value| {
        let service = scene.core.service();
        ReleaseOnDrop(
            service
                .pty
                .park_before_dispatch_pass(task.as_str().unwrap()),
        )
    };
    let (mut queued, first) =
        QueuedTask::prepared_by((false, 20, false), "", false, Gives::Work, |_| (), parked).await;
    assert!(
        first.0.parks_within(BOUND),
        "the queue made no try for the idle worker"
    );
    let service = queued.scene.core.service();
    let task = queued.task.as_str().unwrap().to_owned();
    let letter = ReleaseOnDrop(service.pty.park_before_dispatch_letter(&task));
    queued
        .scene
        .role
        .reports("UserPromptSubmit", json!({"prompt":"Count on"}))
        .await;
    drop(first);
    assert!(
        letter.0.parks_within(BOUND),
        "the queue prepared no letter for the worker in its turn"
    );

    // The turn ends and the gate stops the worker at the project's threshold, all of it while the
    // prepared letter is held.
    queued.scene.role.reports("Stop", json!({})).await;
    let vendor = queued.vendor.as_ref().expect("a project that waits");
    vendor.says(99, queued.scene.reset);
    queued.scene.at_ceiling(99).await;
    tokio::time::timeout(BOUND, queued.scene.enforce())
        .await
        .expect("the gate pass waits for the held letter")
        .unwrap();
    queued.scene.gate_ended_source("project_threshold");

    // The letter's pass ends, and the next one is held before its try.
    let next = ReleaseOnDrop(service.pty.park_before_dispatch_pass(&task));
    drop(letter);
    let began = Instant::now();
    while !next.0.parks_within(Duration::from_millis(50)) {
        if queued.entry().await["state"] != "queued" {
            break;
        }
        assert!(began.elapsed() < BOUND, "the queue made no further try");
    }
    let entry = queued.entry().await;
    assert_eq!(
        entry["state"],
        "queued",
        "the letter's last look met a completed stop, stale looks {:?}: {entry}",
        stale_looks(&queued.scene.core)
    );
    assert!(entry.get("assignment_id").is_none(), "{entry}");
    assert_eq!(queued.scene.generations(), [1]);
    assert_no_launch(&queued.scene.core);
    assert_eq!(
        queued.briefs_sent_on().await,
        0,
        "a letter to the ended worker"
    );

    drop(next);
    queued.waits_stopped_at_threshold(99).await;

    // Room under the reset of the stopped window lifts nothing: the stored threshold stop holds
    // through three of the queue's minutes of 600 ms.
    let scene = &queued.scene;
    let vendor = queued.vendor.as_ref().expect("a project that waits");
    vendor.says(20, scene.reset);
    scene.pair.first.reading(&scene.core, 20, scene.reset);
    let began = Instant::now();
    while began.elapsed() < Duration::from_millis(3 * 600) {
        let entry = queued.entry().await;
        assert_eq!(entry["state"], "queued", "{entry}");
        assert_no_launch(&queued.scene.core);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    queued.waits_stopped_at_threshold(99).await;

    // A later reset from the vendor shows that the stopped window has lifted.
    queued.scene.reset += 60 * MINUTE;
    queued.goes_out_once_with_room().await;
    assert_eq!(queued.scene.generations(), [1, 2]);
    assert_eq!(
        queued.briefs_sent_on().await,
        0,
        "the brief went out as a letter too"
    );
    let letters = store(&queued.scene.core)
        .lock()
        .unwrap()
        .role_queued_mail(queued.scene.role_id())
        .unwrap();
    assert!(
        letters.iter().all(|mail| !mail.text.contains(BOUND_BRIEF)),
        "the brief went out as a letter too: {letters:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_follow_restores_the_queued_limit_hold_after_an_internal_failure() {
    let mut queued = QueuedTask::given(false, 98).await;
    queued.waits_at(98).await;

    let service = queued.scene.core.service();
    let op = queued.op.as_str().unwrap().to_owned();
    let task = queued.task.as_str().unwrap();
    let next_try = ReleaseOnDrop(service.pty.park_before_dispatch_pass(task));
    assert!(
        next_try.0.parks_within(BOUND),
        "the queue never retried the limit hold"
    );
    let second_hold = ReleaseOnDrop(service.pty.park_after_dispatch_pass(&op));
    drop(next_try);
    assert!(
        second_hold.0.parks_within(BOUND),
        "the second limit hold was not saved"
    );
    let held = queued.entry().await;
    queued.holds(&held, 98);

    let fault = ReleaseOnDrop(service.pty.fail_dispatch_follow(&op));
    drop(second_hold);
    assert!(
        fault.0.parks_within(BOUND),
        "the queue never tried to follow the held task"
    );
    let failed = ReleaseOnDrop(service.pty.park_after_dispatch_pass(&op));
    drop(fault);
    assert!(
        failed.0.parks_within(BOUND),
        "the internal failure was not settled"
    );
    let waiting = queued.entry().await;
    assert_eq!(waiting["state"], "queued", "{waiting}");
    assert_eq!(waiting["error"]["code"], "internal", "{waiting}");
    assert_eq!(waiting["error"]["details"]["internal_failures"], 1);
    assert_eq!(
        waiting["error"]["details"]["before_internal"],
        held["error"]
    );

    let recovered = ReleaseOnDrop(service.pty.park_after_held_follow(&op));
    drop(failed);
    assert!(
        recovered.0.parks_within(BOUND),
        "no good follow during the limit hold"
    );
    let waiting = queued.entry().await;
    assert_eq!(waiting["state"], "queued", "{waiting}");
    assert_eq!(
        waiting["error"], held["error"],
        "the limit hold must replace the internal streak"
    );
    queued.holds(&waiting, 98);
    assert_no_launch(&queued.scene.core);
}
