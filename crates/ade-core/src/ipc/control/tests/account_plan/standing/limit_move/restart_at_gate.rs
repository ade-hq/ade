//! Startup after a stop at a subscription gate. The core and store are real, and the client is
//! the managed Claude fixture. Only the test controls where the old core stops.
use super::*;
mod linked_key;
mod retained;
use crate::{
    ipc::control::tests::stop_reasons::{Lead, Work},
    pick::after_choice,
    store::{EndReason, MoveRecord},
    wire::accounts::MoveState,
};

struct Scene {
    core: Core,
    owner: Client,
    pair: Pair,
    role: Role,
    reset: i64,
}

impl Scene {
    async fn new() -> Self {
        Self::with_core(looks_often("")).await
    }

    async fn with_core(core: Core) -> Self {
        park_gate_checks(&core.service());
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        pack_git(&core, true);
        let role = worker(&core, &mut owner, &pair, "restart-at-gate").await;
        let recovery = store(&core)
            .lock()
            .unwrap()
            .recovery_policy(role.id.as_str().unwrap())
            .unwrap();
        assert!(
            recovery.is_none_or(|policy| !policy.on_reset && !policy.on_reboot && !policy.on_crash),
            "the fixture exercises automatic moves with ordinary recovery off"
        );
        Self {
            core,
            owner,
            pair,
            role,
            reset: in_an_hour(),
        }
    }

    fn id(&self) -> &str {
        self.role.terminal["id"].as_str().unwrap()
    }

    fn role_id(&self) -> &str {
        self.role.id.as_str().unwrap()
    }

    fn moves(&self) -> Vec<MoveRecord> {
        store(&self.core)
            .lock()
            .unwrap()
            .moves_of(self.id())
            .unwrap()
    }

    fn generations(&self) -> Vec<u64> {
        store(&self.core)
            .lock()
            .unwrap()
            .generations(Some(self.id()))
            .unwrap()
            .into_iter()
            .map(|generation| generation.n)
            .collect()
    }

    fn automatic(&self, enabled: bool) {
        plan(
            &self.core,
            &self.pair.project,
            &[(&self.pair.first, None), (&self.pair.second, None)],
            &[],
            enabled,
        );
        let enabled_now = store(&self.core)
            .lock()
            .unwrap()
            .project_account_plan(&self.pair.project)
            .unwrap()
            .plan
            .auto_move;
        assert_eq!(enabled_now, enabled);
    }

    async fn at_ceiling(&mut self, used: u8) {
        idle(
            &self.core,
            &mut self.role.peer,
            &self.role.terminal,
            &self.role.launch,
        )
        .await;
        self.pair.first.reading(&self.core, used, self.reset);
    }

    fn enforce(&self) -> tokio::task::JoinHandle<()> {
        let service = self.core.service();
        let scope = GateScope::Terminal(self.id().into());
        tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope))
    }

    fn gate_ended_source(&self, kind: &str) {
        let source = store(&self.core)
            .lock()
            .unwrap()
            .generation(self.id(), 1)
            .unwrap()
            .unwrap();
        assert!(source.ended_at.is_some(), "{source:?}");
        assert_eq!(source.survivors, crate::wire::terminals::Survivors::None);
        let adapter = adapter(&self.core, &self.role.terminal).unwrap();
        assert_eq!(adapter["binding"]["gate_stop"]["gate"], kind, "{adapter}");
    }

    async fn cut_before_move_row(&mut self, used: u8) {
        let (release, check) = self.hold_before_move_row(used).await;
        self.stop_before_move_row(release, check).await;
    }

    /// The picker chose the spare after the gate stop, but admission has yet to write a move row.
    async fn hold_before_move_row(
        &mut self,
        used: u8,
    ) -> (mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
        self.at_ceiling(used).await;
        let (chosen, choice) = mpsc::sync_channel(1);
        let (release, held) = mpsc::channel::<()>();
        after_choice::set(&self.pair.project, move |account| {
            chosen.send(account.to_owned()).unwrap();
            let _ = held.recv_timeout(BOUND);
        });
        let check = self.enforce();
        assert_eq!(
            choice.recv_timeout(BOUND).expect("the pre-row gate choice"),
            self.pair.second.id
        );
        self.gate_ended_source(if used == 100 {
            "vendor_limit"
        } else {
            "project_threshold"
        });
        assert!(
            self.moves().is_empty(),
            "the gate cut precedes the move row"
        );
        assert_eq!(self.generations(), [1]);
        (release, check)
    }

    async fn stop_before_move_row(
        &self,
        release: mpsc::Sender<()>,
        check: tokio::task::JoinHandle<()>,
    ) {
        // Refuse further vendor work and invalidate the parked choice before letting it unwind.
        // Restore room for the new core after the old check has joined.
        begin_shutdown(&self.core);
        self.pair.second.reading(&self.core, 100, self.reset);
        release.send(()).unwrap();
        check.await.unwrap();
        assert!(self.moves().is_empty(), "the closing core admitted a move");
        assert!(blocks(&self.core, &self.role).is_empty());
        self.pair.second.reading(&self.core, 20, self.reset);
        assert_no_launch(&self.core);
    }

    async fn cut_automatic_move(&mut self, target_started: bool) -> MoveRecord {
        self.at_ceiling(99).await;
        let service = self.core.service();
        let gate = if target_started {
            service.pty.park_check_of(self.id())
        } else {
            service.pty.park_carried_of(self.id())
        };
        let check = self.enforce();
        let parked = gate.parks_within(BOUND);
        if !parked {
            gate.open();
        }
        assert!(parked, "the automatic move never reached its restart cut");
        begin_shutdown(&self.core);
        gate.open();
        check.await.unwrap();
        if target_started {
            assert_resume(
                &last_launch(&self.core),
                &self.pair.second,
                &self.role.launch,
            );
            assert_eq!(self.generations(), [1, 2]);
        } else {
            assert_eq!(self.generations(), [1]);
            assert_no_launch(&self.core);
        }
        self.gate_ended_source("project_threshold");
        let moves = self.moves();
        let [moved] = moves.as_slice() else {
            panic!("expected the automatic move at the cut, got {moves:?}");
        };
        assert!(moved.op_id.is_none());
        assert_eq!(
            moved.state,
            if target_started {
                MoveState::Verifying
            } else {
                MoveState::Starting
            }
        );
        assert!(moved.finished_at.is_none());
        moved.clone()
    }

    async fn restart(&mut self) {
        self.core.restart_with(park_gate_checks);
        self.owner = self.core.owner().await;
    }

    fn listen_in_english(&self) {
        let state = self.core.service().platform.paths.dirs().state.clone();
        fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
    }

    /// A restart after which the case reads what the person's desktop is given.
    async fn reopen_and_listen(&mut self) {
        self.listen_in_english();
        self.core.restart_with(|service| {
            park_gate_checks(service);
            service.notifications.test_capture(service);
        });
        self.owner = self.core.owner().await;
    }

    /// The notices of a stop that this core gave the person.
    fn stop_notices(&self) -> Vec<String> {
        let mut shown = self.core.service().notifications.test_shown();
        shown.retain(|text| text.starts_with("Stopped"));
        shown
    }

    fn interrupted(&self, before: &MoveRecord) -> MoveRecord {
        let moves = self.moves();
        let after = moves
            .iter()
            .find(|row| row.move_id == before.move_id)
            .unwrap();
        assert_eq!(after.op_id, before.op_id);
        assert_eq!(after.generation, 1);
        assert_eq!(after.from_account_id, before.from_account_id);
        assert_eq!(after.to_account_id, before.to_account_id);
        assert_eq!(after.state, MoveState::Failed);
        let failure = after.failure.as_ref().unwrap();
        assert_eq!(failure.code, "interrupted");
        assert_eq!(failure.details["phase"], json!(before.state));
        assert!(after.finished_at.is_some());
        assert!(after.outcome.is_none());
        after.clone()
    }

    async fn observe(&self) {
        // Wait for at least one completed duty pass on this core, even if the timer won the first
        // pass. Startup recovery has already finished when owner() returns.
        let service = self.core.service();
        let before = service.recovery.passes_begun();
        wait("completed startup duty pass", || {
            (service.recovery.passes_begun() >= before + 2).then_some(())
        })
        .await;
    }

    async fn resume_on(&self, target: &Account) -> (Launch, Client) {
        self.observe().await;
        let launch = self.core.launches.recv_timeout(BOUND).unwrap_or_else(|_| {
            panic!(
                "ADE-1167: the current plan must launch generation 2 on {}; generations {:?}, moves {:?}",
                target.id,
                self.generations(),
                self.moves()
            )
        });
        assert_resume(&launch, target, &self.role.launch);
        let terminal = json!({"id": self.id(), "generation": 2});
        let peer = verified_claude(&self.core, &terminal, &launch, true).await;
        wait("one verified automatic successor", || {
            let moves = self.moves();
            (moves
                .iter()
                .filter(|row| row.state == MoveState::Done)
                .count()
                == 1)
                .then_some(())
        })
        .await;
        let current = self.moves();
        let moved = current
            .iter()
            .find(|row| row.state == MoveState::Done)
            .unwrap();
        assert!(moved.op_id.is_none());
        assert_eq!(moved.generation, 1);
        assert_eq!(moved.to_account_id, target.id);
        (launch, peer)
    }

    async fn stays(&self, generations: &[u64]) {
        self.observe().await;
        assert_eq!(self.generations(), generations);
        assert_no_launch(&self.core);
    }
}

fn park_gate_checks(service: &Arc<Service>) {
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
}

fn begin_shutdown(core: &Core) {
    let service = core.service();
    service.pty.begin_stop();
    service.accounts.folders.begin_stop();
}

/// A second contender must see the instance lock while the first is ready to settle the move.
fn competing_core_is_refused(core: &Core) {
    let failure = run_service(
        core.machine.another_instance(),
        Options::default(),
        ipc::default_limits(),
        None,
        |_| panic!("a second core opened the same store"),
    )
    .unwrap_err();
    assert_eq!(failure.exit_status(), 3, "{failure:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_tells_once_after_the_choice_is_interrupted() {
    let mut scene = Scene::new().await;
    scene.listen_in_english();
    {
        let service = scene.core.service();
        service.notifications.test_capture(&service);
    }
    scene.cut_before_move_row(100).await;
    let before = scene.stop_notices();
    assert!(
        before.is_empty(),
        "ADE-1195: told before the choice settled: {before:?}"
    );

    scene.pair.second.reading(&scene.core, 100, scene.reset);
    scene.reopen_and_listen().await;
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
    let expected = {
        let service = scene.core.service();
        let shared = store(&scene.core);
        let db = shared.lock().unwrap();
        let label = db
            .account(&scene.pair.first.id)
            .unwrap()
            .unwrap()
            .account
            .label;
        let after = crate::tasks::ended::after_stop(&service, &db, scene.id(), true).unwrap();
        assert!(after.no_account && !after.goes_on);
        crate::notifications::Stopped::Gate(
            crate::wire::accounts::LimitGateKind::VendorLimit,
            100,
            &label,
        )
        .text(
            &after,
            &chrono::Local::now(),
            crate::notifications::Language::English,
        )
    };
    // The manual tick bypasses the supervisor's timer. Let the core finish its choice first.
    wait("the core settles the interrupted gate stop", || {
        (!scene.core.service().gate_restart_held(scene.id(), 1)).then_some(())
    })
    .await;
    scene.core.service().test_tick_gate_restarts();
    assert_eq!(scene.stop_notices(), [expected]);
    scene.reopen_and_listen().await;
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
    assert!(scene.stop_notices().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_tells_once_when_shutdown_follows_the_no_account_decision() {
    let mut scene = Scene::new().await;
    let (work, _lead) = give_work(&mut scene).await;
    scene.listen_in_english();
    {
        let service = scene.core.service();
        service.notifications.test_capture(&service);
    }
    scene.pair.second.reading(&scene.core, 100, scene.reset);
    scene.at_ceiling(100).await;
    let decision = crate::pty::tests_hook::park_at("before gate settles the stop", scene.id());
    let check = scene.enforce();
    assert!(
        decision.parks_within(BOUND),
        "the gate did not reach settlement"
    );
    let ended = work.ended(&scene.core);
    let told = work.told(&scene.core);
    begin_shutdown(&scene.core);
    decision.open();
    check.await.unwrap();
    assert_eq!(ended["reason"], "no_account", "{ended}");
    assert!(
        told.iter().any(|(_, text)| {
            text.contains("Its limit is used up and no other account has room.")
        }),
        "{told:?}"
    );
    assert!(scene.stop_notices().is_empty());
    assert!(scene.moves().is_empty());

    scene.reopen_and_listen().await;
    scene.core.service().test_tick_gate_restarts();
    scene.stays(&[1]).await;
    let notices = scene.stop_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(work.told(&scene.core), told);
    assert!(scene.moves().is_empty());
    scene.reopen_and_listen().await;
    scene.core.service().test_tick_gate_restarts();
    assert!(scene.stop_notices().is_empty());
    assert_eq!(work.told(&scene.core), told);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_stop_tells_once_when_shutdown_follows_a_recorded_wait() {
    let mut scene = Scene::new().await;
    scene.listen_in_english();
    {
        let service = scene.core.service();
        service.notifications.test_capture(&service);
    }
    write_hold(&store(&scene.core), &scene.pair.second.id, scene.reset);
    scene.at_ceiling(100).await;
    let decision = crate::pty::tests_hook::park_at("before gate settles the stop", scene.id());
    let check = scene.enforce();
    assert!(
        decision.parks_within(BOUND),
        "the gate did not reach settlement"
    );
    let waits = blocks(&scene.core, &scene.role);
    assert_eq!(waits.len(), 1, "the wait for the held spare: {waits:?}");
    let pending = store(&scene.core)
        .lock()
        .unwrap()
        .pending_gate_continuations()
        .unwrap();
    assert_eq!(
        pending,
        [(scene.id().to_owned(), 1)],
        "the wait leaves the stop to the core that tells it"
    );
    begin_shutdown(&scene.core);
    decision.open();
    check.await.unwrap();
    let mut notices = scene.stop_notices();
    assert!(scene.moves().is_empty());

    scene.reopen_and_listen().await;
    scene.core.service().test_tick_gate_restarts();
    notices.extend(scene.stop_notices());
    assert_eq!(
        notices.len(),
        1,
        "ADE-1227: one notice for one stop: {notices:?}"
    );
    assert_eq!(scene.generations(), [1]);
    assert_eq!(blocks(&scene.core, &scene.role), waits);
    scene.reopen_and_listen().await;
    scene.core.service().test_tick_gate_restarts();
    assert!(scene.stop_notices().is_empty());
    assert_eq!(blocks(&scene.core, &scene.role), waits);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_without_a_move_row_resumes_work_and_delivers_the_letter_once() {
    let mut scene = Scene::new().await;
    let (work, letter) = give_work_and_mail(&mut scene).await;
    scene.cut_before_move_row(99).await;
    scene.reopen_and_listen().await;
    competing_core_is_refused(&scene.core);
    let (launch, peer) = scene.resume_on(&scene.pair.second).await;
    read_letter_once(&scene.core, &launch, &work, &letter).await;
    scene.stays(&[1, 2]).await;
    let moves = scene.moves();
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(
        scene.stop_notices(),
        Vec::<String>::new(),
        "the agent moved"
    );
    drop(peer);
    scene.reopen_and_listen().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), moves);
    assert_work_and_mail(&scene, &work, &letter);
    assert_eq!(
        scene.stop_notices(),
        Vec::<String>::new(),
        "the agent moved"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_without_a_move_row_can_resume_after_vendor_exhaustion() {
    let mut scene = Scene::new().await;
    scene.cut_before_move_row(100).await;
    scene.restart().await;
    let _successor = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_before_target_spawn_keeps_the_receipt_and_chooses_again() {
    let mut scene = Scene::new().await;
    let third = Account::register(
        &scene.core,
        &mut scene.owner,
        "third",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let old = scene.cut_automatic_move(false).await;
    // These changes represent the durable inputs seen by the next core.
    approve_claude_copy(&scene.core, &scene.pair.project, &[&third]);
    scene.pair.second.reading(&scene.core, 100, scene.reset);
    third.reading(&scene.core, 20, scene.reset);
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&scene.pair.first, None), (&third, None)],
        &[],
        true,
    );
    scene.restart().await;
    let receipt = scene.interrupted(&old);
    let (_, peer) = scene.resume_on(&third).await;
    scene.stays(&[1, 2]).await;
    let moves = scene.moves();
    assert_eq!(moves.len(), 2, "{moves:?}");
    assert_eq!(scene.interrupted(&old), receipt);
    drop(peer);
    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), moves);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_after_target_spawn_keeps_the_receipt_without_another_launch() {
    let mut scene = Scene::new().await;
    let old = scene.cut_automatic_move(true).await;
    scene.restart().await;
    let receipt = scene.interrupted(&old);
    scene.stays(&[1, 2]).await;
    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), [receipt]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_before_the_source_stops_has_no_gate_stop_to_continue() {
    let mut scene = Scene::new().await;
    scene
        .role
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id": "still-working", "prompt": "Finish this turn"}),
        )
        .await;
    wait("the source is still in its turn", || {
        (scene.role.state(&scene.core) == "running").then_some(())
    })
    .await;
    scene.pair.first.reading(&scene.core, 99, scene.reset);
    scene.enforce().await.unwrap();
    assert!(traced(&scene.core, "account.gate_pending") > 0);
    assert!(terminal_generation(&scene.core, &scene.role.terminal, 1).is_some());
    scene.restart().await;
    let source = store(&scene.core)
        .lock()
        .unwrap()
        .generation(scene.id(), 1)
        .unwrap()
        .unwrap();
    assert_eq!(source.end_reason, Some(EndReason::CoreStop));
    assert!(adapter(&scene.core, &scene.role.terminal).unwrap()["binding"]["gate_stop"].is_null());
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_respects_a_person_stop_of_the_gate_stopped_generation() {
    let mut scene = Scene::new().await;
    let (release, check) = scene.hold_before_move_row(99).await;
    let args = json!({"role_id": scene.role.id, "expect_generation": 1, "grace_ms": 0});
    let stopped = scene
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["outcome"], "already_exited", "{stopped}");
    let mark = store(&scene.core)
        .lock()
        .unwrap()
        .person_stop(scene.role_id())
        .unwrap();
    assert!(mark.is_some(), "the stop must be durable before restart");
    scene.stop_before_move_row(release, check).await;
    scene.restart().await;
    scene.stays(&[1]).await;
    assert_eq!(
        store(&scene.core)
            .lock()
            .unwrap()
            .person_stop(scene.role_id())
            .unwrap(),
        mark
    );
    assert!(scene.moves().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_does_not_repeat_a_move_requested_by_a_person() {
    let mut scene = Scene::new().await;
    scene.automatic(false);
    scene.at_ceiling(99).await;
    scene.enforce().await.unwrap();
    scene.gate_ended_source("project_threshold");
    let gate = scene.core.service().pty.park_carried_of(scene.id());
    let mut person = scene.core.owner().await;
    let op = Uuid::now_v7();
    let args = json!({
        "role_id": scene.role.id, "expect_generation": 1, "session": "resume",
        "account_id": scene.pair.second.id,
    });
    let press = tokio::spawn(async move { person.mutation("agent.relaunch", args, op).await });
    let parked = gate.parks_within(BOUND);
    if !parked {
        gate.open();
    }
    assert!(parked, "the person's move must reach the pre-spawn cut");
    let before = scene.moves();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].op_id, Some(op));
    assert_eq!(before[0].state, MoveState::Starting);
    assert_eq!(scene.generations(), [1]);
    scene.automatic(true);
    begin_shutdown(&scene.core);
    gate.open();
    scene.restart().await;
    let receipt = scene.interrupted(&before[0]);
    scene.stays(&[1]).await;
    assert_eq!(scene.moves(), [receipt]);
    drop(press);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_respects_the_policy_changed_to_wait() {
    let mut scene = Scene::new().await;
    let old = scene.cut_automatic_move(false).await;
    scene.automatic(false);
    scene.restart().await;
    let interrupted = scene.interrupted(&old);
    assert_waiting_at_the_gate(&mut scene, "project_threshold").await;
    assert_eq!(scene.moves(), [interrupted]);
}

/// The gate stops the agent with automatic moves off and tells the person. Then moves are on, the
/// person gives the client back to the plan, and the core closes before the move starts its target.
/// The notices of the first core, and the move as it stood at the cut.
async fn told_stop_then_cut_automatic_move(scene: &mut Scene) -> (Vec<String>, MoveRecord) {
    scene.listen_in_english();
    {
        let service = scene.core.service();
        service.notifications.test_capture(&service);
    }
    let pinned = json!({"role_id": scene.role.id, "client_chosen": true});
    ok(&scene.owner.req("role.set_profile", pinned).await);
    scene.automatic(false);
    scene.at_ceiling(99).await;
    scene.enforce().await.unwrap();
    scene.gate_ended_source("project_threshold");
    let notices = scene.stop_notices();
    assert_eq!(notices.len(), 1, "the stop itself is told: {notices:?}");
    let pending = store(&scene.core)
        .lock()
        .unwrap()
        .pending_gate_continuations()
        .unwrap();
    assert!(pending.is_empty(), "{pending:?}");

    scene.automatic(true);
    let gate = scene.core.service().pty.park_carried_of(scene.id());
    let back = json!({"role_id": scene.role.id, "client_chosen": false});
    ok(&scene.owner.req("role.set_profile", back).await);
    let parked = gate.parks_within(BOUND);
    if !parked {
        gate.open();
    }
    assert!(parked, "the automatic move never reached its restart cut");
    let moves = scene.moves();
    let [old] = moves.as_slice() else {
        panic!("expected one automatic move, got {moves:?}");
    };
    assert!(old.op_id.is_none());
    assert_eq!(old.state, MoveState::Starting);
    assert_eq!(scene.generations(), [1]);
    begin_shutdown(&scene.core);
    gate.open();
    (notices, old.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_does_not_tell_again_a_stop_told_before_an_interrupted_automatic_move() {
    let mut scene = Scene::new().await;
    let (mut notices, old) = told_stop_then_cut_automatic_move(&mut scene).await;
    scene.automatic(false);

    scene.reopen_and_listen().await;
    let receipt = scene.interrupted(&old);
    scene.core.service().test_tick_gate_restarts();
    notices.extend(scene.stop_notices());
    assert_eq!(
        notices.len(),
        1,
        "ADE-1227: one notice for one stop: {notices:?}"
    );
    assert_eq!(scene.moves(), [receipt]);
    assert_eq!(scene.generations(), [1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_still_moves_a_stop_told_before_an_interrupted_automatic_move() {
    let mut scene = Scene::new().await;
    let (mut notices, old) = told_stop_then_cut_automatic_move(&mut scene).await;

    scene.reopen_and_listen().await;
    let receipt = scene.interrupted(&old);
    let (_, peer) = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    notices.extend(scene.stop_notices());
    assert_eq!(
        notices.len(),
        1,
        "ADE-1227: one notice for one stop: {notices:?}"
    );
    let moves = scene.moves();
    assert_eq!(moves.len(), 2, "{moves:?}");
    assert_eq!(scene.interrupted(&old), receipt);
    drop(peer);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_keeps_a_told_retry_when_the_core_closes_before_its_first_tick() {
    // No periodic pass: the second core closes before any tick.
    let mut scene = plan_removal_scene().await;
    let (mut notices, old) = told_stop_then_cut_automatic_move(&mut scene).await;

    scene.reopen_and_listen().await;
    let receipt = scene.interrupted(&old);
    assert_eq!(scene.moves().as_slice(), std::slice::from_ref(&receipt));
    assert_eq!(scene.generations(), [1]);
    notices.extend(scene.stop_notices());

    scene.reopen_and_listen().await;
    let service = scene.core.service();
    let tick = tokio::task::spawn_blocking(move || service.test_tick_gate_restarts());
    let launch = scene
        .core
        .launches
        .recv_timeout(BOUND)
        .expect("the retry starts the agent on the spare");
    assert_resume(&launch, &scene.pair.second, &scene.role.launch);
    let terminal = json!({"id": scene.id(), "generation": 2});
    let peer = verified_claude(&scene.core, &terminal, &launch, true).await;
    tick.await.unwrap();
    wait("the retried move", || {
        let moves = scene.moves();
        (moves
            .iter()
            .filter(|row| row.state == MoveState::Done)
            .count()
            == 1)
            .then_some(())
    })
    .await;
    notices.extend(scene.stop_notices());
    assert_eq!(
        notices.len(),
        1,
        "ADE-1227: one notice for one stop: {notices:?}"
    );
    let moves = scene.moves();
    assert_eq!(moves.len(), 2, "{moves:?}");
    assert_eq!(scene.interrupted(&old), receipt);
    assert_eq!(scene.generations(), [1, 2]);
    drop(peer);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_waits_if_every_account_is_now_full() {
    let mut scene = Scene::new().await;
    let (work, _) = give_work(&mut scene).await;
    scene.cut_before_move_row(100).await;
    scene.pair.second.reading(&scene.core, 100, scene.reset);
    assert_ne!(work.ended(&scene.core)["reason"], "no_account");
    scene.restart().await;
    wait(
        "ADE-1167: the ordinary no-account result from the startup choice",
        || (work.ended(&scene.core)["reason"] == "no_account").then_some(()),
    )
    .await;
    assert_waiting_at_the_gate(&mut scene, "vendor_limit").await;
    let told = work.told(&scene.core);
    assert!(
        told.iter().any(|(_, text)| {
            text.contains("Its limit is used up and no other account has room.")
        }),
        "{told:?}"
    );
    scene.restart().await;
    scene.stays(&[1]).await;
    assert_eq!(work.told(&scene.core), told);
    assert!(scene.moves().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_does_not_use_a_superseded_stop() {
    let mut scene = Scene::new().await;
    scene.at_ceiling(99).await;
    let check = scene.enforce();
    let launch = last_launch(&scene.core);
    let peer = arrives(&scene.core, &scene.role, &launch).await;
    check.await.unwrap();
    scene.gate_ended_source("project_threshold");
    let history = scene.moves();
    assert_eq!(scene.generations(), [1, 2]);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].state, MoveState::Done);
    drop(peer);
    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), history);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_waits_for_conversation_copy_permission() {
    let mut scene = Scene::new().await;
    scene.cut_before_move_row(99).await;
    assert_eq!(
        scene.core.db().execute(
            "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1 AND account_id = ?2",
            params![scene.pair.project, scene.pair.second.id],
        ).unwrap(),
        1
    );
    scene.restart().await;
    wait(
        "ADE-1167: the usual copy permission reason for the spare",
        || {
            scene.moves().into_iter().find(|moved| {
                moved.state == MoveState::Failed
                    && moved.failure.as_ref().is_some_and(|error| {
                        error.details.get("reason") == Some(&json!("claude_copy_approval"))
                            && error.details.get("account_id") == Some(&json!(scene.pair.second.id))
                    })
            })
        },
    )
    .await;
    scene.stays(&[1]).await;
    let refused = scene.moves();
    assert_eq!(refused.len(), 1);
    scene.restart().await;
    scene.stays(&[1]).await;
    assert_eq!(scene.moves(), refused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_waits_for_charge_consent_without_spawning() {
    let mut scene = Scene::new().await;
    let (work, _) = give_work(&mut scene).await;
    scene.cut_before_move_row(100).await;
    under_lock(&scene.core, || {
        assert_eq!(
            scene
                .core
                .db()
                .execute(
                    "UPDATE accounts SET overage = 'unknown' WHERE id = ?1",
                    [&scene.pair.second.id],
                )
                .unwrap(),
            1
        );
    });
    let notice = |core: &Core| {
        work.told(core).into_iter().any(|(_, text)| {
            text.contains(
                "Nobody has checked whether this account can charge extra after the limit.",
            )
        })
    };
    assert!(
        !notice(&scene.core),
        "the old core never saw the billing change"
    );
    scene.restart().await;
    wait(
        "ADE-1167: the ordinary unchecked-charge notice from the startup choice",
        || notice(&scene.core).then_some(()),
    )
    .await;
    assert_waiting_at_the_gate(&mut scene, "vendor_limit").await;
    let told = work.told(&scene.core);
    scene.restart().await;
    scene.stays(&[1]).await;
    assert_eq!(work.told(&scene.core), told);
    assert!(scene.moves().is_empty());
}

async fn assert_waiting_at_the_gate(scene: &mut Scene, gate: &str) {
    scene.stays(&[1]).await;
    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["limit_goes_on", "account_limit_policy"])
        .collect();
    let (mut window, _) = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await;
    let reply = window
        .req("terminal.list", json!({"project_id": scene.pair.project}))
        .await;
    let tab = ok(&reply)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == scene.role.terminal["id"])
        .unwrap();
    assert_eq!(tab["agent"]["gate_stop"]["gate"], gate, "{tab}");
    assert_eq!(tab["limit_goes_on"], false, "{tab}");
}

const LETTER: &str = "Include the last row in the count";

async fn give_work(scene: &mut Scene) -> (Work, Launch) {
    let (started, launch) = scene
        .core
        .launch(
            &mut scene.owner,
            &scene.pair.project,
            &scene.pair.second.id,
            "lead",
            "lead",
        )
        .await;
    let mut lead = Lead::of(&scene.core, &scene.pair.project, &started, &launch).await;
    let work = lead.gives(&json!({"role": {"id": scene.role.id}})).await;
    (work, launch)
}

async fn give_work_and_mail(scene: &mut Scene) -> (Work, Value) {
    let (work, launch) = give_work(scene).await;
    let (mut sender, _) = scene.core.capability(&launch).await;
    let sent = sender
        .mutation(
            "mail.send",
            json!({
                "project_id": scene.pair.project, "task_id": work.task,
                "to": {"kind":"role", "role_id":scene.role.id}, "text": LETTER,
            }),
            Uuid::now_v7(),
        )
        .await;
    let message = &ok(&sent)["message"];
    assert_eq!(message["delivery"]["state"], "queued", "{sent}");
    assert_eq!(message["delivery"]["deliveries"], 0, "{sent}");
    (work, message["id"].clone())
}

async fn read_letter_once(core: &Core, launch: &Launch, work: &Work, letter: &Value) {
    let (mut worker, welcome) = core.capability(launch).await;
    assert_eq!(welcome["principal"]["generation"], 2);
    let query = json!({"task_id": work.task});
    let inbox = worker.req("mail.inbox", query.clone()).await;
    let found: Vec<_> = ok(&inbox)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["id"] == *letter)
        .collect();
    assert_eq!(found.len(), 1, "{inbox}");
    assert_eq!(found[0]["text"], LETTER);
    ok(&worker
        .req("mail.ack", json!({"message_ids": [letter]}))
        .await);
    let next = worker.req("mail.inbox", query).await;
    assert!(
        ok(&next)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|message| message["id"] != *letter),
        "{next}"
    );
}

fn assert_work_and_mail(scene: &Scene, work: &Work, letter: &Value) {
    let db = scene.core.db();
    let mut statement = db
        .prepare(
            "SELECT a.id, g.generation FROM task_assignments a
         JOIN assignment_generations g ON g.assignment_id = a.id
         WHERE a.task_id = ?1 AND a.role_id = ?2 AND a.purpose = 'work'
         ORDER BY g.generation",
        )
        .unwrap();
    let rows = statement
        .query_map(params![work.task, scene.role_id()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|(_, generation)| *generation)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        rows[0].0, rows[1].0,
        "both generations worked on the same assignment"
    );
    let assignments: i64 = db.query_row(
        "SELECT count(*) FROM task_assignments WHERE task_id = ?1 AND role_id = ?2 AND purpose = 'work'",
        params![work.task, scene.role_id()],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(assignments, 1);
    let mut messages = db.prepare(
        "SELECT id, state, deliveries FROM messages WHERE task_id = ?1 AND to_role_id = ?2 AND text = ?3",
    ).unwrap();
    let delivered = messages
        .query_map(params![work.task, scene.role_id(), LETTER], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        delivered,
        [(letter.as_str().unwrap().to_owned(), "acked".into(), 1)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_gate_restart_without_a_move_row_resumes_work_once() {
    codex_gate_restart(99, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_gate_restart_refuses_a_broken_spare_and_tells_the_lead_once() {
    codex_gate_restart(99, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_gate_restart_at_vendor_limit_names_the_unchecked_charge_on_a_broken_spare() {
    codex_gate_restart(100, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_codex_move_restores_the_same_session_when_target_trust_is_revoked_after_stop() {
    use crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks;

    let core = looks_often("");
    park_gate_checks(&core.service());
    let processes = Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    });
    core.service().set_test_codex_processes(processes.clone());
    let launches = fake_codex_with(&core, |_, _| {}, {
        let processes = Arc::downgrade(&processes);
        move |pid, _| {
            let processes = processes.upgrade().unwrap();
            let stamp = processes.live_stamp(pid).unwrap();
            processes
                .interactive
                .lock()
                .unwrap()
                .insert(pid, stamp.start);
        }
    });
    let mut owner = core.owner().await;
    let project = core.project("team");
    pack_git(&core, true);
    let source = Account::create_codex(&mut owner, "codex-source").await;
    let target = Account::create_codex(&mut owner, "codex-target").await;
    for account in [&source, &target] {
        account.catalogue(&["gpt-6.2-sol"]);
    }
    let target_config = target.home.join("config.toml");
    let without_approval = fs::read(&target_config).unwrap();
    let reset = in_an_hour();
    for account in [&source, &target] {
        trust_hooks(&core, account);
        account.reading(&core, 20, reset);
    }

    let started = start_codex(&mut owner, &project, &source, "worker").await;
    assert_account(&started, &source);
    let terminal = &started["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let first = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&source, &first);
    report_codex(
        &core,
        terminal,
        &first,
        processes.live_stamp(first.pid).unwrap(),
        false,
    )
    .await;

    let full = json!({"rateLimits":{
        "limitId":"codex",
        "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset / 1000},
        "credits":{"hasCredits":false,"unlimited":false,"balance":"0"},
    }});
    fs::write(source.home.join(CODEX_LIMIT_ANSWER), full.to_string()).unwrap();
    source.reading(&core, 100, reset);
    for (event, error) in [
        ("task_started", Value::Null),
        (
            "task_complete",
            json!({"message":"Fixture limit","codex_error_info":"usage_limit_exceeded"}),
        ),
    ] {
        append_launch_record(
            &source,
            &first,
            json!({"type":"event_msg","timestamp":timestamp(now()),
                "payload":{"type":event,"turn_id":"move-trust","error":error}}),
        );
    }
    wait("the source is idle at its limit", || {
        let state = adapter(&core, terminal)?;
        (state["binding"]["state"] == "at_limit"
            && state["turn"]["end"]["processes"] == "nothing"
            && state["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;

    let gate = core.service().pty.park_carried_of(id);
    let mut person = core.owner().await;
    let args = json!({"terminal_id":id,"expect_generation":1,"to_account_id":target.id});
    let press =
        tokio::spawn(async move { person.mutation("account.move", args, Uuid::now_v7()).await });
    let parked = gate.parks_within(BOUND);
    if !parked {
        gate.open();
        let response = tokio::time::timeout(BOUND, press).await.unwrap().unwrap();
        panic!("the admitted move never reached the post-stop check: {response}");
    }
    let (generations, moves) = {
        let handle = store(&core);
        let db = handle.lock().unwrap();
        (db.generations(Some(id)), db.moves_of(id))
    };
    let launched_while_parked = launches.try_recv();
    let revoked = fs::write(&target_config, without_approval);
    gate.open();

    let generations = generations.unwrap();
    let [ended] = generations.as_slice() else {
        panic!("only the old generation may exist before rechecking: {generations:?}");
    };
    assert_eq!(ended.n, 1);
    assert!(ended.ended_at.is_some(), "{ended:?}");
    assert_eq!(ended.survivors, crate::wire::terminals::Survivors::None);
    let moves = moves.unwrap();
    let [moving] = moves.as_slice() else {
        panic!("one manual move must reach the check: {moves:?}");
    };
    assert_eq!(moving.state, MoveState::Starting);
    assert_eq!(moving.to_account_id, target.id);
    assert!(launched_while_parked.is_err());
    revoked.unwrap();

    let response = tokio::time::timeout(BOUND, press).await.unwrap().unwrap();
    let move_id = &ok(&response)["move"]["move_id"];
    let resumed = launches
        .recv_timeout(BOUND)
        .expect("the old account must resume after the target loses approval");
    assert_eq!(
        resumed.env.get(OsStr::new("CODEX_HOME")),
        first.env.get(OsStr::new("CODEX_HOME")),
        "the sole replacement must be on the source account"
    );
    assert_eq!(resumed.session, first.session);
    let current = wait("generation 2 running on rollback", || {
        terminal_generation(&core, terminal, 2)
    })
    .await;
    report_codex(
        &core,
        &current,
        &resumed,
        processes.live_stamp(resumed.pid).unwrap(),
        true,
    )
    .await;
    wait("the restored binding is usable", || {
        let state = adapter(&core, &current)?;
        (state["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    wait("the move has settled", || {
        let handle = store(&core);
        let db = handle.lock().unwrap();
        let moved = db.account_move(move_id.as_str()?).ok()??;
        (moved.state == MoveState::Failed).then_some(())
    })
    .await;
    let answer = owner
        .req("account.move.get", json!({"move_id":move_id}))
        .await;
    let moved = &ok(&answer)["move"];
    assert_eq!(moved["outcome"], "rolled_back", "{moved}");
    assert_eq!(moved["failure"]["code"], "move_not_supported", "{moved}");
    assert_eq!(
        moved["failure"]["details"]["reason"], "codex_trust_pending",
        "{moved}"
    );
    let bound = store(&core)
        .lock()
        .unwrap()
        .claude_account(id, 2)
        .unwrap()
        .unwrap();
    assert_eq!(bound.account_id, source.id);
    assert!(launches.try_recv().is_err());
}

async fn codex_gate_restart(used: u8, break_spare: bool) {
    use crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks;
    use std::io::Write as _;

    async fn observe_startup(core: &Core) {
        drop(core.owner().await);
        let service = core.service();
        let before = service.recovery.passes_begun();
        wait("a completed recovery pass", || {
            (service.recovery.passes_begun() >= before + 2).then_some(())
        })
        .await;
    }

    let mut core = looks_often("");
    park_gate_checks(&core.service());
    let processes = Arc::new(RebootCodexProcesses {
        machine: core.machine.clone(),
        program: core.root.path().canonicalize().unwrap().join("bin/codex"),
        interactive: Mutex::default(),
    });
    core.service().set_test_codex_processes(processes.clone());
    let probes = Arc::new(Mutex::new(Vec::new()));
    let requests = probes.clone();
    let launches = fake_codex_with(
        &core,
        move |ctx, method| {
            if matches!(method, "account/read" | "account/rateLimits/read") {
                let home = ctx
                    .environment()
                    .get(OsStr::new("CODEX_HOME"))
                    .unwrap()
                    .to_os_string();
                requests.lock().unwrap().push((home, method.to_owned()));
            }
        },
        {
            let processes = Arc::downgrade(&processes);
            move |pid, _| {
                let processes = processes.upgrade().unwrap();
                let stamp = processes.live_stamp(pid).unwrap();
                processes
                    .interactive
                    .lock()
                    .unwrap()
                    .insert(pid, stamp.start);
            }
        },
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    pack_git(&core, true);
    let source = Account::create_codex(&mut owner, "codex-source").await;
    let spare = Account::create_codex(&mut owner, "codex-spare").await;
    let reset = in_an_hour();
    for account in [&source, &spare] {
        account.catalogue(&["gpt-6.2-sol"]);
        trust_hooks(&core, account);
        account.reading(&core, 20, reset);
    }
    plan(
        &core,
        &project,
        &[(&source, None), (&spare, None)],
        &[],
        true,
    );
    set_project_threshold(&core, &project, 99);

    let started = owner
        .mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":"worker","title":"Worker"},
                "client":"codex", "cwd":{"kind":"project"}, "control":{"set":"worker"}}),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&started);
    assert_account(started, &source);
    let first = launches
        .recv_timeout(BOUND)
        .expect("the source Codex launch");
    let terminal = &started["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let role = started["role"]["id"].as_str().unwrap();
    {
        let handle = store(&core);
        let db = handle.lock().unwrap();
        assert!(db.role_choice(role).unwrap().is_none());
        assert!(
            db.recovery_policy(role)
                .unwrap()
                .is_none_or(|policy| { !policy.on_reset && !policy.on_reboot && !policy.on_crash })
        );
    }
    write_codex_rollout(&source, &first);
    wait("the running Codex source", || {
        terminal_generation(&core, terminal, 1)
    })
    .await;
    report_codex(
        &core,
        terminal,
        &first,
        processes.live_stamp(first.pid).unwrap(),
        false,
    )
    .await;

    let lead_started = owner
        .mutation(
            "agent.start",
            json!({"project_id":project, "role":{"key":"lead","title":"Lead"},
                "client":"codex", "account_id":spare.id,
                "cwd":{"kind":"project"}, "control":{"set":"lead"}}),
            Uuid::now_v7(),
        )
        .await;
    let lead_started = ok(&lead_started);
    let lead_launch = launches.recv_timeout(BOUND).expect("the lead Codex launch");
    let mut lead = Lead::of(&core, &project, lead_started, &lead_launch).await;
    let work = lead.gives(started).await;
    drop(lead);
    let work_generations = |core: &Core| {
        let db = core.db();
        let mut statement = db
            .prepare(
                "SELECT a.id, g.generation FROM task_assignments a
                 LEFT JOIN assignment_generations g ON g.assignment_id = a.id
                 WHERE a.task_id = ?1 AND a.role_id = ?2 AND a.purpose = 'work'
                 ORDER BY g.generation",
            )
            .unwrap();
        statement
            .query_map(params![work.task, role], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let initial_work = work_generations(&core);
    let [(assignment, Some(1))] = initial_work.as_slice() else {
        panic!("the source must own one work assignment: {initial_work:?}");
    };

    let limits = json!({"rateLimits":{
        "limitId":"codex",
        "primary":{"usedPercent":used,"windowDurationMins":300,"resetsAt":reset / 1000},
        "credits":{"hasCredits":false,"unlimited":false,"balance":"0"},
    }});
    fs::write(source.home.join(CODEX_LIMIT_ANSWER), limits.to_string()).unwrap();
    source.reading(&core, used, reset);
    codex_notify(&mut owner, terminal, &first.session).await;
    let (chosen, choice) = mpsc::sync_channel(1);
    let (release, held) = mpsc::channel::<()>();
    after_choice::set(&project, move |account| {
        chosen.send(account.to_owned()).unwrap();
        let _ = held.recv_timeout(BOUND);
    });
    let check = {
        let service = core.service();
        let turns = service.pty.test_take_turn_gates();
        let scope = turns
            .into_iter()
            .find(|scope| matches!(scope, GateScope::Turn(terminal, 1, _) if terminal == id))
            .expect("the source Codex turn queued a gate check");
        tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope))
    };
    assert_eq!(
        choice
            .recv_timeout(BOUND)
            .expect("the pre-row Codex gate choice"),
        spare.id
    );
    let snapshot = |core: &Core| {
        let handle = store(core);
        let db = handle.lock().unwrap();
        (db.generations(Some(id)).unwrap(), db.moves_of(id).unwrap())
    };
    let (generations, moves) = snapshot(&core);
    let [ended] = generations.as_slice() else {
        panic!("only the source generation can exist at the cut: {generations:?}");
    };
    assert_eq!(ended.n, 1);
    assert!(ended.ended_at.is_some(), "{ended:?}");
    assert_eq!(ended.survivors, crate::wire::terminals::Survivors::None);
    let stop = &adapter(&core, terminal).unwrap()["binding"]["gate_stop"];
    if used == 100 {
        assert_eq!(stop["gate"], "vendor_limit", "{stop}");
    } else {
        assert_eq!(stop["gate"], "project_threshold", "{stop}");
        assert_eq!(stop["percent"], 99, "{stop}");
    }
    assert!(moves.is_empty(), "the Codex cut precedes the move row");

    begin_shutdown(&core);
    spare.reading(&core, 100, reset);
    release.send(()).unwrap();
    check.await.unwrap();
    let (generations, moves) = snapshot(&core);
    assert_eq!(generations.len(), 1);
    assert!(moves.is_empty(), "the closing core admitted a Codex move");
    assert!(
        store(&core)
            .lock()
            .unwrap()
            .active_move_block(id)
            .unwrap()
            .is_none(),
        "the old core must leave no recorded retry"
    );
    assert!(
        launches.try_recv().is_err(),
        "Codex launched before restart"
    );
    spare.reading(&core, 20, reset);
    if break_spare {
        let handle = store(&core);
        let mut db = handle.lock().unwrap();
        let mut row = db.account(&spare.id).unwrap().unwrap();
        assert!(row.account.limits.is_some());
        assert!(db.retire_codex_charge_scope(&mut row, now()).unwrap());
        let broken = db.account(&spare.id).unwrap().unwrap();
        assert!(broken.charges.codex_scope_broken());
        assert!(broken.account.limits.is_none());
        probes.lock().unwrap().clear();
    }
    writeln!(
        std::io::stderr(),
        "ADE1167 Codex gate={} generation=1 moves=0",
        stop["gate"].as_str().unwrap()
    )
    .unwrap();

    drop(owner);
    let restart = |core: &mut Core| {
        let processes = processes.clone();
        core.restart_with(move |service| {
            park_gate_checks(service);
            service.set_test_codex_processes(processes);
        });
    };
    restart(&mut core);
    observe_startup(&core).await;
    competing_core_is_refused(&core);
    if break_spare {
        let notices = wait("the lead learns why the worker stayed stopped", || {
            let told = work.told(&core);
            (!core.service().gate_restart_held(id, 1) && !told.is_empty()).then_some(told)
        })
        .await;
        let ended = work.ended(&core);
        let (reason, explanation) = if used == 100 {
            (
                "no_account",
                "Nobody has checked whether this account can charge extra after the limit.",
            )
        } else {
            (
                "gate_stop",
                "the account reached the project's subscription usage threshold",
            )
        };
        assert_eq!(ended["reason"], reason, "{ended}");
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].0["result"], reason, "{notices:?}");
        assert!(notices[0].1.contains(explanation), "{notices:?}");
        assert!(
            notices[0].1.contains("the work by worker stopped."),
            "{notices:?}"
        );
        let check_stopped = |core: &Core| {
            let (generations, moves) = snapshot(core);
            assert_eq!(generations.len(), 1, "{generations:?}");
            assert_eq!(generations[0].n, 1);
            assert!(moves.is_empty(), "{moves:?}");
            assert_eq!(work_generations(core), initial_work);
            assert_eq!(work.told(core), notices);
            assert_eq!(work.rows(core), std::slice::from_ref(&ended));
            assert!(
                launches.try_recv().is_err(),
                "the broken spare took the work"
            );
            assert!(
                store(core)
                    .lock()
                    .unwrap()
                    .pending_gate_continuations()
                    .unwrap()
                    .is_empty()
            );
        };
        check_stopped(&core);
        restart(&mut core);
        observe_startup(&core).await;
        check_stopped(&core);
        let probes = probes.lock().unwrap();
        for method in ["account/read", "account/rateLimits/read"] {
            let count = probes
                .iter()
                .filter(|(home, request)| home == spare.home.as_os_str() && request == method)
                .count();
            assert!(
                count <= 1,
                "repeated spare {method} over two starts: {count}"
            );
        }
        return;
    }
    let next = launches.recv_timeout(BOUND).unwrap_or_else(|_| {
        let (generations, moves) = snapshot(&core);
        panic!("ADE-1167 Codex: the current plan must launch generation 2 on {}; generations {generations:?}, moves {moves:?}", spare.id);
    });
    assert_eq!(
        next.env.get(OsStr::new("CODEX_HOME")),
        Some(spare.home.as_os_str())
    );
    assert_eq!(next.session, first.session);
    assert!(
        next.args
            .windows(2)
            .any(|pair| pair[0] == "resume" && pair[1] == first.session)
    );
    let successor = json!({"id": id, "generation": 2});
    wait("the running Codex successor", || {
        terminal_generation(&core, &successor, 2)
    })
    .await;
    report_codex(
        &core,
        &successor,
        &next,
        processes.live_stamp(next.pid).unwrap(),
        true,
    )
    .await;
    wait("one completed automatic Codex move", || {
        let (_, moves) = snapshot(&core);
        matches!(moves.as_slice(), [moved] if moved.state == MoveState::Done).then_some(())
    })
    .await;
    observe_startup(&core).await;
    let (generations, moves) = snapshot(&core);
    assert_eq!(
        generations.iter().map(|row| row.n).collect::<Vec<_>>(),
        [1, 2]
    );
    let [moved] = moves.as_slice() else {
        panic!("expected one automatic Codex move: {moves:?}");
    };
    assert_eq!(moved.state, MoveState::Done);
    assert!(moved.op_id.is_none());
    assert_eq!(moved.generation, 1);
    assert_eq!(moved.from_account_id, source.id);
    assert_eq!(moved.to_account_id, spare.id);
    assert!(launches.try_recv().is_err(), "Codex launched twice");

    restart(&mut core);
    observe_startup(&core).await;
    let (generations, after) = snapshot(&core);
    assert_eq!(
        generations.iter().map(|row| row.n).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(after, moves);
    assert!(
        launches.try_recv().is_err(),
        "Codex relaunched on the second restart"
    );
    assert_eq!(
        work_generations(&core),
        [(assignment.clone(), Some(1)), (assignment.clone(), Some(2))]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_tells_no_room_once_while_another_drain_completes() {
    struct Release(Arc<Gate>);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.open();
        }
    }

    let mut scene = Scene::new().await;
    let (work, _) = give_work(&mut scene).await;
    let other_project = scene.core.project("other-team");
    let other_account = Account::register(
        &scene.core,
        &mut scene.owner,
        "other-account",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    other_account.reading(&scene.core, 20, scene.reset);
    plan(
        &scene.core,
        &other_project,
        &[(&other_account, None)],
        &[],
        false,
    );
    let (other, original) = scene
        .core
        .launch(
            &mut scene.owner,
            &other_project,
            &other_account.id,
            "other-worker",
            "worker",
        )
        .await;
    let other_peer = verified_claude(&scene.core, &other["terminal"], &original, false).await;
    reboot_policy(&mut scene.owner, &other).await;
    let (lead, launch) = scene
        .core
        .launch(
            &mut scene.owner,
            &other_project,
            &other_account.id,
            "other-lead",
            "lead",
        )
        .await;
    let mut lead = Lead::of(&scene.core, &other_project, &lead, &launch).await;
    // Only this task reads origin in the second checkout.
    let project = scene
        .core
        .root
        .path()
        .canonicalize()
        .unwrap()
        .join("other-team");
    let git = scene.core.root.path().join("bin/git");
    scene.core.machine.register_program(
        git,
        Arc::new(move |ctx: ProcCtx, args| {
            match args.last().map(String::as_str) {
                Some("--version") => ctx.write_out(b"git version 2.49.0\n").unwrap(),
                Some("--show-toplevel") => ctx
                    .write_out(format!("{}\n", project.display()).as_bytes())
                    .unwrap(),
                Some("--git-common-dir") => ctx
                    .write_out(format!("{}\n", project.join(".git").display()).as_bytes())
                    .unwrap(),
                Some("origin") => ctx
                    .write_out(b"https://github.com/example/team.git\n")
                    .unwrap(),
                _ if args
                    .iter()
                    .any(|arg| matches!(arg.as_str(), "check-ignore" | "ls-files" | "status")) => {}
                _ => {
                    ctx.exit(1);
                    return;
                }
            }
            ctx.exit(0);
        }),
    );
    let other_work = lead.gives(&other).await;
    pack_git(&scene.core, true);
    assert!(other_work.told(&scene.core).is_empty());

    scene.cut_before_move_row(100).await;
    scene.pair.second.reading(&scene.core, 100, scene.reset);
    drop(other_peer);

    let terminal = scene.id().to_owned();
    let (armed, barrier) = mpsc::sync_channel(1);
    scene.core.restart_with(move |service| {
        park_gate_checks(service);
        armed
            .send(Release(service.pty.park_gate_restart_of(&terminal)))
            .unwrap_or_else(|_| {
                panic!("the gate restart barrier receiver closed");
            });
    });
    let release = barrier
        .recv_timeout(BOUND)
        .expect("the startup gate barrier");
    scene.owner = scene.core.owner().await;
    assert!(
        release.0.parks_within(BOUND),
        "the startup decision must hold the stopped role"
    );

    let other_id = other["terminal"]["id"].as_str().unwrap();
    {
        let shared = store(&scene.core);
        let db = shared.lock().unwrap();
        assert!(db.gate_continuation_claimed(scene.id(), 1).unwrap());
        assert_eq!(
            db.generation(other_id, 1).unwrap().unwrap().end_reason,
            Some(EndReason::CoreStop)
        );
        assert!(!db.drains().unwrap().contains_key(&(other_id.to_owned(), 1)));
    }
    assert!(
        work.told(&scene.core).is_empty(),
        "no stop notice while the choice owns the stop"
    );
    let other_notices = other_work.told(&scene.core);
    assert_eq!(other_notices.len(), 1, "{other_notices:?}");

    let successor = last_launch(&scene.core);
    assert_resume(&successor, &other_account, &original);
    let current = json!({"id": other_id, "generation": 2});
    let proof = verified_claude(&scene.core, &current, &successor, true).await;
    wait("the other role is watching generation 2", || {
        let shared = store(&scene.core);
        let db = shared.lock().unwrap();
        let episode = db
            .open_episode(other["role"]["id"].as_str().unwrap())
            .unwrap()?;
        (episode.target_generation == Some(2)
            && episode.state == crate::store::EpisodeState::Watching)
            .then_some(())
    })
    .await;
    assert_eq!(other_work.told(&scene.core), other_notices);
    assert!(work.told(&scene.core).is_empty());
    assert_no_launch(&scene.core);

    drop(release);
    let notices = wait("ADE-1167: one no-room notice after the held choice", || {
        let told = work.told(&scene.core);
        (work.ended(&scene.core)["reason"] == "no_account" && !told.is_empty()).then_some(told)
    })
    .await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0]
            .1
            .contains("Its limit is used up and no other account has room.")
    );
    wait("the held decision settled", || {
        (!scene.core.service().gate_restart_held(scene.id(), 1)).then_some(())
    })
    .await;

    let closed = scene.owner.mutation("task.close", json!({
        "task_id": other_work.task, "outcome": "abandoned", "note": "The fixture work is finished",
        "withdraw": true,
    }), Uuid::now_v7()).await;
    ok(&closed);
    let stopped = scene
        .owner
        .mutation(
            "agent.stop",
            json!({
                "role_id": other["role"]["id"], "expect_generation": 2, "grace_ms": 0,
            }),
            Uuid::now_v7(),
        )
        .await;
    ok(&stopped);
    drop(proof);
    scene.restart().await;
    scene.stays(&[1]).await;
    assert_eq!(work.told(&scene.core), notices);
    assert_eq!(other_work.told(&scene.core), other_notices);
    assert!(scene.moves().is_empty());
    assert!(
        store(&scene.core)
            .lock()
            .unwrap()
            .generation(other_id, 3)
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_tells_the_stop_after_a_persons_copy_refusal_before_the_claim() {
    refused_manual_gate_move(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_keeps_the_stop_until_a_persons_in_flight_move_fails() {
    refused_manual_gate_move(true).await;
}

async fn refused_manual_gate_move(in_flight: bool) {
    // Drive the real restart pass at the requested cut. The periodic pass is outside BOUND.
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut scene = Scene::with_core(core).await;
    let (work, _) = give_work(&mut scene).await;
    scene.cut_before_move_row(99).await;
    assert!(work.told(&scene.core).is_empty());
    assert_eq!(
        scene.core.db().execute(
            "DELETE FROM project_claude_copy_accounts WHERE project_id = ?1 AND account_id = ?2",
            params![scene.pair.project, scene.pair.second.id],
        ).unwrap(),
        1
    );
    scene.reopen_and_listen().await;
    let service = scene.core.service();
    assert!(service.gate_restart_held(scene.id(), 1));
    assert!(work.ended(&scene.core).is_null());

    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["limit_goes_on", "account_limit_policy"])
        .collect();
    let (mut window, _) = scene
        .core
        .hello(scene.core.owner_pid, None, &features)
        .await;
    window.keep_events();
    let before = gate_restart_tab(&mut window, &scene).await;
    assert_eq!(
        before["agent"]["gate_stop"]["gate"], "project_threshold",
        "{before}"
    );
    assert!(before["limit_goes_on"].is_null(), "{before}");
    ok(&window
        .req("events.subscribe", json!({"topics": ["terminals"]}))
        .await);

    let op = Uuid::now_v7();
    let args = json!({
        "role_id": scene.role.id, "expect_generation": 1, "session": "resume",
        "by_plan": true, "expect_account_id": scene.pair.second.id,
    });
    let answer = if in_flight {
        struct Release(Arc<Gate>);
        impl Drop for Release {
            fn drop(&mut self) {
                self.0.open();
            }
        }

        let choice = Release(service.pty.park_gate_restart_of(scene.id()));
        let first_pass = {
            let service = service.clone();
            tokio::task::spawn_blocking(move || service.test_tick_gate_restarts())
        };
        assert!(
            choice.0.parks_within(BOUND),
            "the claim did not reach the choice"
        );
        assert!(
            store(&scene.core)
                .lock()
                .unwrap()
                .gate_continuation_claimed(scene.id(), 1)
                .unwrap()
        );

        let refusal = Release(service.pty.park_move_copy_approval_of(scene.id()));
        let mut person = scene.core.owner().await;
        let press_args = args.clone();
        let press =
            tokio::spawn(async move { person.mutation("agent.relaunch", press_args, op).await });
        assert!(
            refusal.0.parks_within(BOUND),
            "the person's move did not reach copy approval"
        );
        let moves = scene.moves();
        assert!(
            matches!(moves.as_slice(), [row] if row.op_id == Some(op) && row.finished_at.is_none()),
            "{moves:?}"
        );
        drop(choice);
        tokio::time::timeout(BOUND, first_pass)
            .await
            .expect("the startup pass must return while the manual move is in flight")
            .unwrap();
        assert!(
            work.told(&scene.core).is_empty(),
            "ADE-1167 B1 in flight: a stop notice arrived before the manual move failed"
        );
        assert!(work.ended(&scene.core).is_null());
        drop(refusal);
        press.await.unwrap()
    } else {
        scene
            .owner
            .mutation("agent.relaunch", args.clone(), op)
            .await
    };
    assert_eq!(answer["error"]["code"], "not_ready", "{answer}");
    assert_eq!(
        answer["error"]["details"]["reason"], "claude_copy_approval",
        "{answer}"
    );
    assert_eq!(
        answer["error"]["details"]["account_id"], scene.pair.second.id,
        "{answer}"
    );
    let moves = scene.moves();
    let [refused] = moves.as_slice() else {
        panic!("expected the person's failed move: {moves:?}");
    };
    assert_eq!(refused.op_id, Some(op));
    assert_eq!(refused.generation, 1);
    assert_eq!(refused.state, MoveState::Failed);
    assert!(refused.finished_at.is_some());
    assert!(
        store(&scene.core)
            .lock()
            .unwrap()
            .pending_gate_continuations()
            .unwrap()
            .is_empty()
    );
    assert!(work.told(&scene.core).is_empty());

    service.test_tick_gate_restarts();
    let notices = work.told(&scene.core);
    let missing_notice = if in_flight {
        "ADE-1167 B1 in flight: one stop notice after the manual move failed"
    } else {
        "ADE-1167 B1 lost claim: one stop notice after the manual copy refusal"
    };
    assert_eq!(notices.len(), 1, "{missing_notice}: {notices:?}");
    let ended = work.ended(&scene.core);
    assert_eq!(ended["reason"], "gate_stop", "{ended}");
    assert_eq!(work.rows(&scene.core), std::slice::from_ref(&ended));
    assert_eq!(
        scene.stop_notices(),
        Vec::<String>::new(),
        "the person's own move took the stop"
    );

    let update = tokio::time::timeout(BOUND, async {
        loop {
            let frame = window.read_frame().await;
            let tab = &frame["data"]["terminal"];
            if frame["name"] == "terminal.updated"
                && tab["id"] == scene.id()
                && tab["limit_goes_on"] == false
            {
                break frame;
            }
        }
    })
    .await
    .expect("ADE-1167 B1: terminal.updated must settle the project-threshold tab");
    let tab = &update["data"]["terminal"];
    assert_eq!(tab["generation"], 1, "{update}");
    assert_eq!(
        tab["agent"]["gate_stop"]["gate"], "project_threshold",
        "{update}"
    );
    assert_eq!(
        gate_restart_tab(&mut window, &scene).await["limit_goes_on"],
        false
    );
    assert_eq!(scene.generations(), [1]);
    assert_no_launch(&scene.core);
    drop(service);
    drop(window);

    scene.reopen_and_listen().await;
    scene.core.service().test_tick_gate_restarts();
    let replay = scene.owner.mutation("agent.relaunch", args, op).await;
    assert_eq!(replay["error"], answer["error"], "{replay}");
    scene.core.service().test_tick_gate_restarts();
    assert_eq!(scene.moves(), moves);
    assert_eq!(scene.generations(), [1]);
    assert_eq!(work.told(&scene.core), notices);
    assert_eq!(work.rows(&scene.core), [ended]);
    assert_no_launch(&scene.core);
    assert_eq!(
        scene.stop_notices(),
        Vec::<String>::new(),
        "after a restart"
    );
}

async fn gate_restart_tab(window: &mut Client, scene: &Scene) -> Value {
    let reply = window
        .req("terminal.list", json!({"project_id": scene.pair.project}))
        .await;
    ok(&reply)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == scene.id())
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_hands_over_once_when_only_another_client_has_room() {
    use crate::{
        ipc::control::tests::account_plan::paid_sign_in::trust_hooks,
        wire::agents::{AdapterHandoverKind, AdapterHandoverPhase},
    };

    let mut scene = Scene::new().await;
    assert!(
        store(&scene.core)
            .lock()
            .unwrap()
            .chosen_client(scene.id())
            .unwrap()
            .is_none(),
        "the fixture must leave the choice of client to the plan"
    );
    let launches = fake_codex(&scene.core);
    let target = Account::create_codex(&mut scene.owner, "codex-spare").await;
    target.catalogue(&["gpt-6.2-sol"]);
    trust_hooks(&scene.core, &target);
    target.reading(&scene.core, 20, scene.reset);
    let old = scene.cut_automatic_move(false).await;
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&scene.pair.first, None)],
        &[&target],
        true,
    );
    let handovers = |scene: &Scene| {
        store(&scene.core)
            .lock()
            .unwrap()
            .handovers_of(scene.role_id())
            .unwrap()
    };
    assert!(handovers(&scene).is_empty());
    assert!(
        launches.try_recv().is_err(),
        "Codex started before the restart"
    );

    scene.restart().await;
    let interrupted = scene.interrupted(&old);
    let next = launches
        .recv_timeout(BOUND)
        .expect("ADE-1167 N3: the restarted gate must launch the other client");
    assert_eq!(
        next.env.get(OsStr::new("CODEX_HOME")),
        Some(target.home.as_os_str())
    );
    assert_model(&next, "gpt-6.2-sol");
    assert_ne!(next.session, scene.role.launch.session);
    assert!(
        next.args
            .iter()
            .all(|arg| arg != "resume" && arg != "--resume")
    );
    let tab = json!({"id": scene.id(), "generation": 2});
    prove_codex(&scene.core, &tab, &next, false).await;
    let history = wait(
        "ADE-1167 N3: one verified cross-client handover after restart",
        || {
            let rows = handovers(&scene);
            matches!(rows.as_slice(), [row] if row.phase == AdapterHandoverPhase::Done)
                .then_some(rows)
        },
    )
    .await;
    let moved = &history[0];
    assert_eq!(moved.kind, AdapterHandoverKind::OtherClient);
    assert_eq!(moved.id, moved.op_id);
    assert_eq!(moved.from_generation, 1);
    assert_eq!(moved.to_generation, Some(2));
    assert_eq!(
        moved.request.to.account_id.as_deref(),
        Some(target.id.as_str())
    );
    assert!(moved.pack_kept);
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves(), std::slice::from_ref(&interrupted));
    assert!(
        launches.try_recv().is_err(),
        "Codex started twice on the first restart"
    );

    scene.restart().await;
    scene.stays(&[1, 2]).await;
    assert_eq!(handovers(&scene), history);
    assert_eq!(scene.moves(), [interrupted]);
    assert!(
        launches.try_recv().is_err(),
        "Codex started again on the second restart"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_monitor_commits_a_refused_gate_end_and_duty_moves_once() {
    retry_gate_end(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_gate_pass_leaves_the_refused_end_to_the_monitor() {
    retry_gate_end(true).await;
}

async fn retry_gate_end(second_pass: bool) {
    let mut scene = Scene::new().await;
    let (work, _lead) = give_work(&mut scene).await;
    let (mut events, _) = scene.core.hello(scene.core.owner_pid, None, FEATURES).await;
    events.keep_events();
    ok(&events
        .req("events.subscribe", json!({"topics":["accounts"]}))
        .await);
    scene.at_ceiling(99).await;
    let service = scene.core.service();
    let monitor = crate::pty::tests_hook::park_at("before monitor retries end", scene.id());
    let database = scene.core.db();
    database
        .execute_batch(
            "CREATE TRIGGER deny_gate_end BEFORE INSERT ON gate_continuations
         BEGIN SELECT RAISE(ABORT, 'refuse the gate end'); END;",
        )
        .unwrap();
    scene.enforce().await.unwrap();
    assert!(
        monitor.parks_within(BOUND),
        "monitor did not find the retained end"
    );
    let before = store(&scene.core)
        .lock()
        .unwrap()
        .generation(scene.id(), 1)
        .unwrap()
        .unwrap();
    assert!(before.ended_at.is_none(), "{before:?}");
    assert!(!service.gate_restart_held(scene.id(), 1));
    assert!(scene.moves().is_empty());
    assert!(work.told(&scene.core).is_empty());
    database
        .execute_batch("DROP TRIGGER deny_gate_end")
        .unwrap();

    // Block the choice until the test can identify the single owner of this move.
    let (started, choice) = mpsc::sync_channel(1);
    let (release, held) = mpsc::channel::<()>();
    after_choice::set(&scene.pair.project, move |account| {
        started.send(account.to_owned()).unwrap();
        let _ = held.recv_timeout(BOUND);
    });
    if second_pass {
        scene.enforce().await.unwrap();
        assert!(scene.moves().is_empty());
        assert!(!service.gate_restart_held(scene.id(), 1));
        assert!(
            store(&scene.core)
                .lock()
                .unwrap()
                .generation(scene.id(), 1)
                .unwrap()
                .unwrap()
                .ended_at
                .is_none()
        );
    }
    monitor.open();
    let chosen = choice.recv_timeout(BOUND);
    let deferred = service.gate_restart_held(scene.id(), 1);
    release.send(()).unwrap();
    assert_eq!(
        chosen.expect("one choice on this core"),
        scene.pair.second.id
    );
    assert!(deferred, "duty owns the monitor retry");
    let _successor = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    scene.gate_ended_source("project_threshold");
    assert_eq!(scene.moves().len(), 1);
    assert!(!service.gate_restart_held(scene.id(), 1));
    assert!(work.told(&scene.core).is_empty(), "the worker resumed");
    ok(&events.req("core.status", json!({})).await);
    let completions = events
        .pending_events
        .as_ref()
        .unwrap()
        .iter()
        .filter(|event| {
            event["name"] == "account.move.updated"
                && event["data"]["move"]["terminal_id"] == scene.id()
                && event["data"]["move"]["state"] == "done"
        })
        .count();
    assert_eq!(completions, 1, "one completed move notice");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_retry_leaves_no_continuation_when_the_policy_changes_to_wait() {
    let mut scene = Scene::new().await;
    let (work, _lead) = give_work(&mut scene).await;
    scene.at_ceiling(99).await;
    let service = scene.core.service();
    let monitor = crate::pty::tests_hook::park_at("before monitor retries end", scene.id());
    let database = scene.core.db();
    database
        .execute_batch(
            "CREATE TRIGGER deny_gate_end BEFORE INSERT ON gate_continuations
         BEGIN SELECT RAISE(ABORT, 'refuse the gate end'); END;",
        )
        .unwrap();
    scene.enforce().await.unwrap();
    assert!(
        monitor.parks_within(BOUND),
        "monitor did not find the retained end"
    );
    let before = store(&scene.core)
        .lock()
        .unwrap()
        .generation(scene.id(), 1)
        .unwrap()
        .unwrap();
    assert!(before.ended_at.is_none(), "{before:?}");
    assert!(!service.gate_restart_held(scene.id(), 1));
    assert!(scene.moves().is_empty());
    assert!(work.told(&scene.core).is_empty());
    database
        .execute_batch("DROP TRIGGER deny_gate_end")
        .unwrap();
    drop(database);

    scene.automatic(false);
    scene.enforce().await.unwrap();
    let committed = store(&scene.core)
        .lock()
        .unwrap()
        .generation(scene.id(), 1)
        .unwrap()
        .unwrap();
    monitor.open();
    assert!(
        committed.ended_at.is_none(),
        "only the monitor may commit {committed:?}"
    );
    wait(
        "monitor committed the gate end and duty settled the stop",
        || {
            let ended = store(&scene.core)
                .lock()
                .unwrap()
                .generation(scene.id(), 1)
                .unwrap()
                .unwrap()
                .ended_at
                .is_some();
            (ended && !service.gate_restart_held(scene.id(), 1)).then_some(())
        },
    )
    .await;
    scene.gate_ended_source("project_threshold");
    assert!(scene.moves().is_empty());
    assert!(!service.gate_restart_held(scene.id(), 1));
    let pending = store(&scene.core)
        .lock()
        .unwrap()
        .pending_gate_continuations()
        .unwrap();
    assert!(
        pending.is_empty(),
        "a gate retry with automatic moves off must leave no continuation: {pending:?}"
    );

    drop(service);
    scene.automatic(true);
    scene.restart().await;
    scene.stays(&[1]).await;
    assert!(scene.moves().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_close_after_the_first_gate_write_moves_once() {
    first_gate_write_during_close(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restarting_after_close_during_the_first_gate_write_moves_once() {
    first_gate_write_during_close(true).await;
}

async fn first_gate_write_during_close(restart: bool) {
    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    let mut scene = Scene::with_core(core).await;
    vendor.says(20, scene.reset);
    scene.at_ceiling(99).await;
    let source = transcript(&scene.role.launch);
    let copied = scene
        .pair
        .second
        .home
        .join(source.strip_prefix(&scene.pair.first.home).unwrap());
    assert!(source.is_file());
    assert!(!copied.try_exists().unwrap());
    let questions = || {
        (
            vendor.status_after.lock().unwrap().len(),
            vendor.asked_of(&scene.pair.second),
        )
    };
    let stopping = crate::pty::tests_hook::park_at("after gate reserves end", scene.id());
    let pass = scene.enforce();
    assert!(stopping.parks_within(BOUND), "gate never chose to stop");
    let before = questions();
    let mut window = scene.core.owner().await;
    let close = tokio::spawn(async move {
        let result = window
            .mutation(
                "core.prepare_window_close",
                json!({"restore":true}),
                Uuid::now_v7(),
            )
            .await;
        (window, result)
    });
    let captured = wait("window recorded its restore list", || {
        store(&scene.core).lock().unwrap().restore_list().unwrap()
    })
    .await;
    let selected = captured
        .roles
        .iter()
        .any(|entry| entry.terminal_id == scene.id());
    stopping.open();
    let (mut window, result) = close.await.unwrap();
    assert!(
        !selected,
        "the window selected a role already stopping at its gate"
    );
    ok(&result);
    pass.await.unwrap();
    scene.gate_ended_source("project_threshold");
    assert_eq!(
        questions(),
        before,
        "no payer or quota check before the close is decided"
    );
    assert!(!copied.try_exists().unwrap());
    assert!(scene.moves().is_empty());
    assert_no_launch(&scene.core);
    assert!(scene.core.service().gate_restart_held(scene.id(), 1));
    if restart {
        scene.restart().await;
    } else {
        ok(&window.req("core.cancel_window_close", json!({})).await);
    }
    let _successor = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves().len(), 1);
    assert!(!scene.core.service().gate_restart_held(scene.id(), 1));
}

async fn plan_removal_scene() -> Scene {
    // Drive the same startup pass as the supervisor, with no periodic pass racing the case.
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    Scene::with_core(core).await
}

async fn cut_plan_removal_before_move(scene: &mut Scene) {
    idle(
        &scene.core,
        &mut scene.role.peer,
        &scene.role.terminal,
        &scene.role.launch,
    )
    .await;
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&scene.pair.second, None)],
        &[],
        true,
    );
    let (chosen, choice) = mpsc::sync_channel(1);
    let (release, held) = mpsc::channel::<()>();
    after_choice::set(&scene.pair.project, move |account| {
        chosen.send(account.to_owned()).unwrap();
        let _ = held.recv_timeout(BOUND);
    });
    let check = scene.enforce();
    assert_eq!(
        choice
            .recv_timeout(BOUND)
            .expect("the old core's pre-row choice"),
        scene.pair.second.id
    );
    {
        let db = store(&scene.core);
        let db = db.lock().unwrap();
        let ended = db.generation(scene.id(), 1).unwrap().unwrap();
        assert!(ended.ended_at.is_some(), "{ended:?}");
        assert_eq!(ended.end_reason, Some(EndReason::Closed));
        assert_eq!(ended.survivors, crate::wire::terminals::Survivors::None);
        let adapter = db.claude_generation(scene.id(), 1).unwrap().unwrap();
        assert!(adapter.removed_from_plan);
        assert!(adapter.binding.gate_stop.is_none());
    }
    assert!(scene.moves().is_empty(), "the stop precedes move admission");
    assert_eq!(scene.generations(), [1]);
    scene.stop_before_move_row(release, check).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_tells_once_when_moves_are_disabled_after_a_plan_removal() {
    let mut scene = plan_removal_scene().await;
    cut_plan_removal_before_move(&mut scene).await;
    scene.reopen_and_listen().await;
    assert!(scene.core.service().gate_restart_held(scene.id(), 1));
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&scene.pair.second, None)],
        &[],
        false,
    );
    // This fixture parks periodic recovery. Check both explicit passes on the same core.
    for _ in 0..2 {
        scene.core.service().test_tick_gate_restarts();
        assert_eq!(scene.generations(), [1]);
        assert_no_launch(&scene.core);
        assert!(scene.moves().is_empty());
        let notices = scene.stop_notices();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            notices[0].contains("left the project account plan"),
            "{notices:?}"
        );
    }
    scene.reopen_and_listen().await;
    scene.core.service().test_tick_gate_restarts();
    assert_eq!(scene.generations(), [1]);
    assert_no_launch(&scene.core);
    assert!(scene.moves().is_empty());
    assert!(scene.stop_notices().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_after_account_removed_from_plan_chooses_once() {
    use crate::ipc::control::tests::account_plan::keep_model::decisions;

    let mut scene = plan_removal_scene().await;
    let third = Account::register(
        &scene.core,
        &mut scene.owner,
        "third",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    cut_plan_removal_before_move(&mut scene).await;
    // The old choice no longer belongs to the plan that the restarted core will see.
    third.reading(&scene.core, 20, scene.reset);
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&third, None)],
        &[],
        true,
    );
    approve_claude_copy(&scene.core, &scene.pair.project, &[&third]);
    let role = json!({"role": {"id": scene.role.id}});
    let before = decisions(&scene.core, &role);

    scene.restart().await;
    let service = scene.core.service();
    let pass = tokio::task::spawn_blocking(move || service.test_tick_gate_restarts());
    let launch = scene.core.launches.recv_timeout(BOUND).unwrap_or_else(|_| {
        panic!(
            "ADE-1180: the restarted core must launch generation 2 on the allowed account; generations {:?}, moves {:?}",
            scene.generations(),
            scene.moves()
        )
    });
    assert_resume(&launch, &third, &scene.role.launch);
    let terminal = json!({"id": scene.id(), "generation": 2});
    let successor = verified_claude(&scene.core, &terminal, &launch, true).await;
    pass.await.unwrap();

    let choices = decisions(&scene.core, &role);
    assert_eq!(choices.len(), before.len() + 1, "{choices:?}");
    assert_eq!(&choices[..before.len()], before.as_slice());
    let moves = scene.moves();
    let [moved] = moves.as_slice() else {
        panic!("expected one automatic move after restart, got {moves:?}");
    };
    assert!(moved.op_id.is_none());
    assert_eq!(moved.state, MoveState::Done);
    assert_eq!(moved.generation, 1);
    assert_eq!(moved.from_account_id, scene.pair.first.id);
    assert_eq!(moved.to_account_id, third.id);
    assert_eq!(moved.vendor_session_id, scene.role.launch.session);
    assert_eq!(choices.last().unwrap()["op_id"], moved.move_id);

    scene.core.service().test_tick_gate_restarts();
    assert_eq!(scene.generations(), [1, 2]);
    assert_eq!(scene.moves(), moves);
    assert_eq!(decisions(&scene.core, &role), choices);
    assert_no_launch(&scene.core);

    drop(successor);
    scene.restart().await;
    scene.core.service().test_tick_gate_restarts();
    assert_eq!(scene.generations(), [1, 2]);
    assert_eq!(scene.moves(), moves);
    assert_eq!(decisions(&scene.core, &role), choices);
    assert_no_launch(&scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gate_restart_keeps_a_role_stopped_if_its_account_is_back_in_plan() {
    let mut scene = plan_removal_scene().await;
    cut_plan_removal_before_move(&mut scene).await;
    scene.automatic(true);
    scene.restart().await;
    let service = scene.core.service();
    service.test_tick_gate_restarts();
    service.test_tick_gate_restarts();

    let mut window = scene.core.owner().await;
    let tab = gate_restart_tab(&mut window, &scene).await;
    assert_eq!(tab["state"], "exited", "{tab}");
    assert_eq!(tab["agent"]["session"]["id"], scene.role.launch.session);
    assert_eq!(scene.generations(), [1]);
    assert!(scene.moves().is_empty());
    assert_no_launch(&scene.core);
}
