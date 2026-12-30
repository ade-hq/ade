//! The person closes the window with a stop of all agents while something else goes on in the core
//! (docs/contracts/core-ipc.md 4.10).
use super::*;

mod after_reset;
mod brought_back;
mod vendor_cutoff;

/// The close lets the requests under way go on for two seconds before it stops the agents.
const NOT_YET: Duration = Duration::from_secs(1);

/// A client that is asked about its limits and does not answer.
#[derive(Default)]
struct Hung {
    holds: AtomicBool,
    release_silent: AtomicBool,
    asked: AtomicBool,
    cut_off: AtomicBool,
}

impl Hung {
    /// From here on the core's Claude Code hangs whenever `holds` is set.
    fn claude(core: &mut Core) -> Arc<Self> {
        Self::register(core, false)
    }

    /// The restore fixtures model the client releasing its folder on closed input.
    fn claude_exits_on_eof(core: &mut Core) -> Arc<Self> {
        Self::register(core, true)
    }

    fn register(core: &mut Core, exits_on_eof: bool) -> Arc<Self> {
        let hung = Arc::new(Self::default());
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let state = hung.clone();
        let claude = core.root.path().canonicalize().unwrap().join("bin/claude");
        core.machine.register_program(
            claude,
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    let home = ctx
                        .environment()
                        .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                        .map(PathBuf::from);
                    let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if claude_answers::asked(&args) {
                    if exits_on_eof && state.holds.load(Ordering::Acquire) {
                        if let Some(request) = claude_answers::request(&ctx)
                            && state.lets_go(&ctx, true)
                        {
                            claude_answers::answer_to(
                                &ctx,
                                &request,
                                claude_answers::Limits::recorded(now()),
                            );
                        }
                    } else if state.lets_go(&ctx, false) {
                        claude_answers::answer(&ctx);
                    }
                    return;
                }
                let session = args
                    .windows(2)
                    .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: Arc::default(),
                })
                .unwrap();
                while !matches!(
                    ctx.next_event(true, BOUND),
                    Ok(Event::Eof | Event::Signal(_)) | Err(_)
                ) {}
            }),
        );
        hung
    }

    /// Whether the client may answer now. It may not once somebody has ended it.
    fn lets_go(&self, ctx: &ProcCtx, exits_on_eof: bool) -> bool {
        while self.holds.load(Ordering::Acquire) && !self.release_silent.load(Ordering::Acquire) {
            self.asked.store(true, Ordering::Release);
            match ctx.next_event(exits_on_eof, Duration::from_millis(20)) {
                Ok(Event::Eof) => return false,
                Ok(Event::Signal(_)) | Err(_) => {
                    self.cut_off.store(true, Ordering::Release);
                    return false;
                }
                Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) => {}
            }
        }
        !self.release_silent.load(Ordering::Acquire)
    }
}

struct Worker {
    id: Value,
    terminal: Value,
    launch: Launch,
    peer: Client,
}

/// An agent with a verified session, on this account.
async fn works(
    core: &Core,
    owner: &mut Client,
    project: &str,
    account: &Account,
    key: &str,
) -> Worker {
    let (started, launch) = core
        .launch(owner, project, &account.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    Worker {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

/// The same with its turn over.
async fn rests(
    core: &Core,
    owner: &mut Client,
    project: &str,
    account: &Account,
    key: &str,
) -> Worker {
    let mut worker = works(core, owner, project, account, key).await;
    idle(core, &mut worker.peer, &worker.terminal, &worker.launch).await;
    worker
}

/// The agent stops at the full window of its account, where a person can move it.
async fn reaches_its_limit(core: &Core, worker: &mut Worker, account: &Account) {
    let (terminal, session) = (&worker.terminal, &worker.launch.session);
    let reset = now() + 3_600_000;
    let failure = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
        "session_id": session});
    hook(&mut worker.peer, terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let window = json!({"used_percentage": 100, "resets_at": reset / 1000});
    let payload = json!({"session_id": session, "rate_limits": {"five_hour": window}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": payload,
        "truncated": false, "payload_bytes": payload.to_string().len(),
    }});
    worker.peer.send(&line).await;
    wait("the full window", || {
        (adapter(core, terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    idle(core, &mut worker.peer, terminal, &worker.launch).await;
    account.reading(core, 100, reset);
}

async fn close(window: &mut Client) -> Value {
    window
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await
}

#[track_caller]
fn assert_stopped(closed: &Value, roles: &[&Worker]) {
    let closed = ok(closed);
    assert_eq!(closed["failures"], json!([]), "{closed}");
    let stopped = closed["stopped"].as_array().unwrap();
    assert_eq!(stopped.len(), roles.len(), "{closed}");
    for role in roles {
        assert!(
            stopped.iter().any(|one| one["role_id"] == role.id),
            "{closed}"
        );
    }
}

/// The agent goes on with its own session, in one new process.
#[track_caller]
fn assert_back_once(core: &Core, role: &Worker, account: &Account) {
    assert_resume(&last_launch(core), account, &role.launch);
    assert!(terminal_generation(core, &role.terminal, 2).is_some());
    assert_no_launch(core);
}

async fn summary(owner: &mut Client) -> Value {
    let status = owner.req("core.status", json!({})).await;
    ok(&status)["restore_summary"].clone()
}

/// Sends a request on a connection of its own and leaves it open.
async fn sends(
    core: &Core,
    op: &'static str,
    args: Value,
) -> tokio::task::JoinHandle<(Client, Value)> {
    let mut person = core.owner().await;
    tokio::spawn(async move {
        let id = (op != "terminal.wait" && op != "core.cancel_window_close").then(Uuid::now_v7);
        let answer = person.call(op, args, id).await;
        (person, answer)
    })
}

/// Event: Claude Code hangs while the person adds an account, and they close the window. The
/// phone gets its answers until the agents are being stopped, and nobody ends the client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_hangs_does_not_keep_the_agents_from_stopping() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let hung = Hung::claude(&mut core);
    let mut owner = core.owner().await;
    let mut phone = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;

    hung.holds.store(true, Ordering::Release);
    let account = json!({"client": "claude_code", "kind": "subscription", "label": "third",
        "overage": "none"});
    let creating = sends(&core, "account.create", account).await;
    wait("the client that hangs", || {
        hung.asked.load(Ordering::Acquire).then_some(())
    })
    .await;

    let sent = Instant::now();
    let closing = sends(&core, "core.prepare_window_close", json!({})).await;
    while sent.elapsed() < NOT_YET {
        let listed = phone.req("terminal.list", json!({})).await;
        // A machine that stood still meanwhile says nothing.
        if sent.elapsed() < NOT_YET {
            ok(&listed);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (mut window, closed) = closing.await.unwrap();
    assert_stopped(&closed, &[&worker]);
    assert!(terminal_generation(&core, &worker.terminal, 1).is_none());
    let refused = phone.req("terminal.list", json!({})).await;
    assert_eq!(refused["error"]["code"], "shutting_down", "{refused}");
    assert!(!creating.is_finished());

    // They keep the window after all, and the client still hangs.
    ok(&window.req("core.cancel_window_close", json!({})).await);
    assert_back_once(&core, &worker, &pair.first);
    assert_eq!(summary(&mut phone).await[0]["state"], "continued");
    assert!(!creating.is_finished());
    assert!(!hung.cut_off.load(Ordering::Acquire));

    hung.holds.store(false, Ordering::Release);
    let (_, created) = creating.await.unwrap();
    let id = ok(&created)["account"]["id"].clone();
    let listed = phone.req("account.list", json!({})).await;
    let accounts = ok(&listed)["accounts"].as_array().unwrap();
    let account = accounts.iter().find(|account| account["id"] == id).unwrap();
    assert_eq!(account["sign_in"]["state"], "signed_in", "{account}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preparing_connection_disconnecting_cancels_the_close() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut window = core.owner().await;
    let mut observer = core.owner().await;
    let pair = Pair::claude(&core, &mut window, false).await;
    let worker = rests(&core, &mut window, &pair.project, &pair.first, "worker").await;
    assert_stopped(&close(&mut window).await, &[&worker]);
    assert!(terminal_generation(&core, &worker.terminal, 1).is_none());
    assert_eq!(
        observer.req("terminal.list", json!({})).await["error"]["code"],
        "shutting_down"
    );

    drop(window);
    let restored = tokio::time::timeout(BOUND, async {
        loop {
            let status = observer.req("core.status", json!({})).await;
            if status["error"]["code"] == "shutting_down" {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            let restored = &ok(&status)["restore_summary"];
            if let Some(line) = restored
                .as_array()
                .into_iter()
                .flatten()
                .find(|line| line["role_id"] == worker.id)
            {
                break line.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the cancellation restores the agent");
    assert_eq!(restored["state"], "continued", "{restored}");
    assert_back_once(&core, &worker, &pair.first);
}

/// Event: an agent or a script waits for another agent (`ade terminal wait`), up to a minute.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_for_an_agent_does_not_keep_it_from_stopping() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    let wait = json!({"watch": [{"terminal_id": worker.terminal["id"]}], "until": ["ended"],
        "wait_ms": 60_000});
    let waiting = sends(&core, "terminal.wait", wait).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished());

    assert_stopped(&close(&mut owner).await, &[&worker]);
    let (_, ended) = waiting.await.unwrap();
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    assert_no_launch(&core);
}

/// Event: the start and the move wait for their project, which a relaunch keeps while it asks a
/// client that hangs. Their turn comes after the stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_and_a_move_that_come_after_the_stop_start_nothing() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Nothing moves the agent at its limit but the person.
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let mut limited = works(&core, &mut owner, &pair.project, &pair.first, "limited").await;
    reaches_its_limit(&core, &mut limited, &pair.first).await;
    let worker = rests(&core, &mut owner, &pair.project, &pair.second, "worker").await;
    let operations = core.service().pty.project_role_operations(&pair.project);
    let (free, freed) = mpsc::channel::<()>();
    let (keep, kept) = mpsc::channel();
    let keeper = thread::spawn(move || {
        let _project = operations.lock().unwrap();
        keep.send(()).unwrap();
        // Ends when `free` is dropped, by a failed case as well.
        let _ = freed.recv();
    });
    kept.recv_timeout(BOUND).unwrap();

    let start = json!({"project_id": pair.project, "role": {"key": "late", "title": "late"},
        "client": "claude_code", "account_id": pair.second.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    let starts = sends(&core, "agent.start", start).await;
    let to = json!({"terminal_id": limited.terminal["id"], "expect_generation": 1,
        "to_account_id": pair.second.id});
    let moves = sends(&core, "account.move", to).await;
    assert_stopped(&close(&mut owner).await, &[&limited, &worker]);
    let early = (starts.is_finished(), moves.is_finished());
    drop(free);
    keeper.join().unwrap();
    let (_, start) = starts.await.unwrap();
    let (_, moved) = moves.await.unwrap();
    assert_eq!(early, (false, false), "start: {start}\nmove: {moved}");
    for late in [start, moved] {
        assert_eq!(late["error"]["code"], "shutting_down", "{late}");
    }
    assert_no_launch(&core);
    assert!(move_states(&core, &limited.terminal).is_empty());
    // The other agent waits for the reset of its account.
    ok(&owner.req("core.cancel_window_close", json!({})).await);
    assert_back_once(&core, &worker, &pair.second);
}

fn relaunch(worker: &Worker, account: &Account) -> Value {
    json!({"role_id": worker.id, "expect_generation": 1, "grace_ms": 0, "session": "resume",
        "account_id": account.id})
}

/// The close comes when the agent has stopped for its successor, and the successor gets no start.
async fn comes_back_at_the_next_start(on_the_other_account: bool) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    let to = if on_the_other_account {
        &pair.second
    } else {
        &pair.first
    };
    let id = worker.terminal["id"].as_str().unwrap();
    let between = core.service().pty.park_restart_of(id);
    let pressed = sends(&core, "agent.relaunch", relaunch(&worker, to)).await;
    assert!(between.parks_within(BOUND), "waiting for the stopped agent");
    let closed = close(&mut owner).await;
    between.open();
    assert_stopped(&closed, &[&worker]);
    let (_, refused) = pressed.await.unwrap();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&core);

    core.restart();
    let mut owner = core.owner().await;
    assert_back_once(&core, &worker, &pair.first);
    let summary = summary(&mut owner).await;
    assert_eq!(summary.as_array().unwrap().len(), 1, "{summary}");
    assert_eq!(summary[0]["state"], "continued", "{summary}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_close_finds_between_two_processes_comes_back() {
    comes_back_at_the_next_start(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_close_finds_on_its_way_to_another_account_comes_back() {
    comes_back_at_the_next_start(true).await;
}

/// Event: they keep the window while one project still waits for its relaunch. The agent of the
/// other project does not wait, and the relaunched one is started by its relaunch only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_that_waits_does_not_hold_the_agents_of_another_after_a_cancel() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let other = core.project("other");
    let waits = rests(&core, &mut owner, &pair.project, &pair.first, "waits").await;
    let free = rests(&core, &mut owner, &other, &pair.first, "free").await;
    let id = waits.terminal["id"].as_str().unwrap();
    let between = core.service().pty.park_restart_of(id);
    let pressed = sends(&core, "agent.relaunch", relaunch(&waits, &pair.first)).await;
    assert!(between.parks_within(BOUND), "waiting for the stopped agent");
    let closed = close(&mut owner).await;
    // A failed case must not leave the core at the gate.
    let cancelled = sends(&core, "core.cancel_window_close", json!({})).await;
    let first = core.launches.recv_timeout(BOUND);
    let done = cancelled.is_finished();
    between.open();
    assert_stopped(&closed, &[&waits, &free]);
    assert_resume(&first.expect("a launch"), &pair.first, &free.launch);
    assert!(!done, "the cancel ended without its other project");

    ok(&pressed.await.unwrap().1);
    ok(&cancelled.await.unwrap().1);
    assert_back_once(&core, &waits, &pair.first);
    let summary = summary(&mut owner).await;
    assert_eq!(summary.as_array().unwrap().len(), 1, "{summary}");
    assert_eq!(summary[0]["role_id"], free.id, "{summary}");
}

/// Event: the disk is full, so the core cannot keep the list of the agents to bring back. It stops
/// none of them then, and says so when there is one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_that_cannot_be_stored_says_that_the_agents_go_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.db()
        .execute_batch(
            "CREATE TRIGGER disk_full BEFORE UPDATE OF restore_list ON window_close
             WHEN NEW.restore_list IS NOT NULL BEGIN SELECT RAISE(ABORT, 'full'); END",
        )
        .unwrap();
    let refused = close(&mut owner).await;
    assert_eq!(refused["error"]["code"], "internal", "{refused}");
    assert!(
        refused["error"]["details"].get("agents_running").is_none(),
        "{refused}"
    );

    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    let refused = close(&mut owner).await;
    assert_eq!(refused["error"]["code"], "internal", "{refused}");
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    assert_eq!(refused["error"]["details"]["agents_running"], true);
    assert!(terminal_generation(&core, &worker.terminal, 1).is_some());

    core.db().execute_batch("DROP TRIGGER disk_full").unwrap();
    assert_stopped(&close(&mut owner).await, &[&worker]);
}

/// Event: the disk is full and the close is refused, and the window asks for something at once. It
/// is answered: nothing was stopped, and the close has given its turn back with its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_request_right_after_a_refused_close_is_admitted() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    core.db()
        .execute_batch(
            "CREATE TRIGGER disk_full BEFORE UPDATE OF restore_list ON window_close
             WHEN NEW.restore_list IS NOT NULL BEGIN SELECT RAISE(ABORT, 'full'); END",
        )
        .unwrap();
    let refused = close(&mut owner).await;
    assert_eq!(refused["error"]["code"], "internal", "{refused}");
    ok(&owner.req("terminal.list", json!({})).await);
}

/// Event: the person keeps the window after all, and it asks for something at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_request_right_after_a_cancelled_close_is_admitted() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    assert_stopped(&close(&mut owner).await, &[]);
    ok(&owner.req("core.cancel_window_close", json!({})).await);
    ok(&owner.req("terminal.list", json!({})).await);
}

fn waiting_episode(core: &Core, worker: &Worker) -> Option<crate::store::Episode> {
    let shared = core.service().store_handle().unwrap();
    let db = shared.lock().unwrap();
    let role = worker.id.as_str().unwrap();
    let episode = db.open_episode(role).unwrap();
    if episode.is_none() {
        let terminal = worker.terminal["id"].as_str().unwrap();
        let generation = db.generation(terminal, 1).unwrap();
        let policy = db.recovery_policy(role).unwrap();
        eprintln!(
            "role={role} armed_at={:?} ended_at={:?} end_reason={:?} gate_stop={:?} mark={:?} drains={:?} move={:?} episodes={:?} history={:?}",
            policy.map(|p| p.armed_at),
            generation.as_ref().and_then(|g| g.ended_at),
            generation.and_then(|g| g.end_reason),
            db.claude_generation(terminal, 1)
                .unwrap()
                .and_then(|g| g.binding.gate_stop),
            db.recovery_mark(terminal, 1),
            db.drains(),
            db.running_move(role).unwrap().map(|m| (m.move_id, m.state)),
            db.episode_of(role, 1)
                .unwrap()
                .map(|e| (e.id, e.state, e.reason)),
            db.recovery_history(role, 0, 100),
        );
    }
    episode
}

async fn awaiting_reset(core: &mut Core) -> (Pair, Worker) {
    let mut owner = core.owner().await;
    let pair = Pair::claude(core, &mut owner, false).await;
    plan(
        core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let mut worker = works(core, &mut owner, &pair.project, &pair.first, "limited").await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({"role_id":worker.id,"on_reboot":false,"on_reset":true,
                "on_crash":false,"authority":"ade","expect_revision":0}),
        )
        .await);
    reaches_its_limit(core, &mut worker, &pair.first).await;
    core.restart();
    (pair, worker)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_durable_person_stop_preempts_the_next_recovery_check() {
    use crate::{
        pty::lifecycle::roles::recovery::Attempt, supervisor::recovery_reason::RecoveryEndReason,
    };

    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (_, worker) = awaiting_reset(&mut core).await;
    let _owner = core.owner().await;
    let role = worker.id.as_str().unwrap();
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let episode = waiting_episode(&core, &worker).unwrap();
    let stop = Uuid::now_v7().to_string();
    // Model a hold already written by a batch whose child stop could not finish.
    core.db()
        .execute(
            "INSERT INTO role_person_stops (role_id, operation_id, stopped_at, actor)
             VALUES (?1, ?2, ?3, 'owner')",
            params![role, stop, now()],
        )
        .unwrap();
    let (attempt, _, _) = service
        .pty
        .recover_role(&service, &shared, &episode, &stop, None);
    assert!(matches!(
        attempt,
        Attempt::Cancel(RecoveryEndReason::Stopped)
    ));
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_committed_quit_without_restore_cancels_waiting_recovery() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (_, worker) = awaiting_reset(&mut core).await;
    let role = worker.id.as_str().unwrap();
    let mut owner = core.owner().await;
    let shared = core.service().store_handle().unwrap();
    let episode = waiting_episode(&core, &worker).unwrap();

    let op_id = Uuid::now_v7();
    assert_stopped(
        &owner
            .mutation("core.prepare_window_close", json!({"restore":false}), op_id)
            .await,
        &[],
    );
    {
        let store = shared.lock().unwrap();
        assert_eq!(
            store.person_stop(role).unwrap().unwrap().0,
            op_id.to_string()
        );
        assert_eq!(store.open_episode(role).unwrap().unwrap().id, episode.id);
    }
    drop(shared);

    // Read the ordered shutdown's commit before another core can run recovery.
    stop_core(&mut core);
    let db = Connection::open_with_flags(&core.store, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let outcome: (String, String) = db
        .query_row(
            "SELECT state, reason FROM recovery_episodes WHERE id = ?1",
            [&episode.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(outcome, ("cancelled".into(), "stopped".into()));
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_quit_without_restore_clears_only_its_holds_on_roles_left_open() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (pair, limited) = awaiting_reset(&mut core).await;
    let mut owner = core.owner().await;
    let draft = rests(&core, &mut owner, &pair.project, &pair.second, "draft").await;
    let closed = rests(&core, &mut owner, &pair.project, &pair.second, "closed").await;
    let prior = rests(&core, &mut owner, &pair.project, &pair.second, "prior").await;
    let prior_stop = Uuid::now_v7();
    ok(&owner
        .mutation(
            "agent.stop",
            json!({"role_id":prior.id,"expect_generation":1,"stop_now":true}),
            prior_stop,
        )
        .await);
    let draft_terminal = draft.terminal["id"].as_str().unwrap();
    core.service()
        .pty
        .test_type(draft_terminal, b"unsent draft");

    let op_id = Uuid::now_v7();
    let mut window = core.owner().await;
    let prepared = window
        .mutation("core.prepare_window_close", json!({"restore":false}), op_id)
        .await;
    let prepared = ok(&prepared);
    assert_eq!(
        prepared["stopped"].as_array().unwrap().len(),
        1,
        "{prepared}"
    );
    assert_eq!(prepared["stopped"][0]["role_id"], closed.id);
    assert_eq!(
        prepared["failures"].as_array().unwrap().len(),
        1,
        "{prepared}"
    );
    assert_eq!(prepared["failures"][0]["role_id"], draft.id);
    assert_eq!(prepared["failures"][0]["reason"], "draft_possible");

    let shared = core.service().store_handle().unwrap();
    let held = |worker: &Worker| {
        shared
            .lock()
            .unwrap()
            .person_stop(worker.id.as_str().unwrap())
            .unwrap()
            .map(|(id, _)| id)
    };
    assert_eq!(held(&draft), Some(op_id.to_string()));
    assert_eq!(held(&limited), Some(op_id.to_string()));
    assert_eq!(held(&closed), Some(op_id.to_string()));
    ok(&window.req("core.cancel_window_close", json!({})).await);
    assert_eq!(held(&draft), None);
    assert_eq!(held(&limited), None);
    assert_eq!(held(&closed), Some(op_id.to_string()));
    assert_eq!(held(&prior), Some(prior_stop.to_string()));
    assert!(core.machine.identity_of(draft.launch.pid).is_some());
    assert!(waiting_episode(&core, &limited).is_some());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gate_ends_the_generation_before_or_after_the_policy_is_armed() {
    use crate::wire::agents::RecoveryCause;
    for arm_first in [false, true] {
        let mut fixture = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let core = &mut fixture;
        let mut owner = core.owner().await;
        let pair = Pair::claude(core, &mut owner, false).await;
        plan(
            core,
            &pair.project,
            &[(&pair.first, None), (&pair.second, None)],
            &[],
            false,
        );
        let mut worker = works(core, &mut owner, &pair.project, &pair.first, "limited").await;

        let terminal = worker.terminal["id"].as_str().unwrap().to_owned();
        let role = worker.id.as_str().unwrap().to_owned();
        if arm_first {
            ok(&owner
                .req(
                    "role.recovery.set",
                    json!({"role_id":worker.id,"on_reboot":false,"on_reset":true,
                "on_crash":false,"authority":"ade","expect_revision":0}),
                )
                .await);
        }
        reaches_its_limit(core, &mut worker, &pair.first).await;
        check_gates(core, &pair.project);
        let ended = wait("the vendor gate to finish generation one", || {
            let shared = core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            let generation = db.generation(&terminal, 1).unwrap()?;
            let end = generation.ended_at?;
            let gate = db
                .claude_generation(&terminal, 1)
                .unwrap()?
                .binding
                .gate_stop?;
            assert_eq!(generation.end_reason, Some(crate::store::EndReason::Closed));
            assert_eq!(gate.gate, crate::wire::accounts::LimitGateKind::VendorLimit);
            (now() > end).then_some(end)
        })
        .await;
        if !arm_first {
            ok(&owner
                .req(
                    "role.recovery.set",
                    json!({"role_id":worker.id,"on_reboot":false,"on_reset":true,
                "on_crash":false,"authority":"ade","expect_revision":0}),
                )
                .await);
        }
        let db = core.db();
        let armed: i64 = db
            .query_row(
                "SELECT armed_at FROM role_recovery WHERE role_id=?1",
                [&role],
                |row| row.get(0),
            )
            .unwrap();
        drop(db);
        assert_eq!(ended < armed, !arm_first);
        core.restart();
        let _new_owner = core.owner().await;
        let shared = core.service().store_handle().unwrap();
        let episode = shared.lock().unwrap().open_episode(&role).unwrap();
        let cause = episode.as_ref().map(|row| row.cause);
        assert_eq!(cause, arm_first.then_some(RecoveryCause::Reset));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relaunch_stopped_before_the_end_write_still_belongs_to_window_restore() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    let id = worker.terminal["id"].as_str().unwrap();
    let between = crate::pty::tests_hook::park_at("after stopping before end write", id);
    let pressed = sends(&core, "agent.relaunch", relaunch(&worker, &pair.first)).await;
    assert!(
        between.parks_within(BOUND),
        "waiting for the replacing stop"
    );
    let closing = sends(&core, "core.prepare_window_close", json!({"restore":true})).await;
    let list = wait("restore list before the end is written", || {
        super::holds::store(&core)
            .lock()
            .unwrap()
            .restore_list()
            .unwrap()
    })
    .await;
    between.open();
    assert!(
        list.roles
            .iter()
            .any(|entry| entry.terminal_id == id && entry.generation == 1)
    );
    let (_window, closed) = closing.await.unwrap();
    assert_stopped(&closed, &[&worker]);
    let (_, refused) = pressed.await.unwrap();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&core);

    core.restart();
    let mut owner = core.owner().await;
    assert_back_once(&core, &worker, &pair.first);
    let summary = summary(&mut owner).await;
    assert_eq!(summary.as_array().unwrap().len(), 1, "{summary}");
    assert_eq!(summary[0]["state"], "continued", "{summary}");
}
