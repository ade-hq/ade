//! The person closes the window with a stop of all agents while something else goes on in the core
//! (docs/contracts/core-ipc.md 4.10).
use super::*;

mod after_reset;
mod antigravity_retry;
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

mod refusals {
    use super::*;
    use crate::store::{EndReason, Episode, EpisodeState};

    const MINUTE: i64 = 60_000;
    const EIGHT_DAYS: i64 = 8 * 24 * 60 * MINUTE;
    const NEXT_CHECK_FEATURE: &str = "restore_next_check_at";

    fn restore_features() -> Vec<&'static str> {
        FEATURES
            .iter()
            .copied()
            .chain(["restore_limit_unknown"])
            .collect()
    }

    async fn tab_and_summary(owner: &mut Client, worker: &Worker) -> (Value, Value) {
        let tabs = owner.req("terminal.list", json!({})).await;
        let tab = ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == worker.terminal["id"])
            .expect("the original tab");
        let status = owner.req("core.status", json!({})).await;
        let entry = ok(&status)["restore_summary"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["role_id"] == worker.id)
            .expect("the original restore summary entry");
        assert_eq!(entry["terminal_id"], tab["id"]);
        (tab.clone(), entry.clone())
    }

    fn assert_no_next_check(tab: &Value, entry: &Value) {
        assert!(
            tab.get("next_check_at").is_none(),
            "the tab still sends a next check: {tab}"
        );
        assert!(
            entry.get("next_check_at").is_none(),
            "the summary still sends a next check: {entry}"
        );
    }

    fn can_ask_claude() -> bool {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            println!("ADE-1153 NOT RUN: Claude Code quota probing is unavailable on Windows");
            ade_platform::fixture_fs::left_out(
                "ADE-473: Windows has no active Claude account usage or model probe",
            );
            return false;
        }
        true
    }

    fn writer(service: &Service) -> std::sync::MutexGuard<'_, ()> {
        let mut held = None;
        wait_blocking("the recovery writer", || {
            held = service.recovery.try_writer();
            held.is_some()
        });
        held.unwrap()
    }

    struct Window {
        core: Core,
        owner: Client,
        welcome: Value,
        pair: Pair,
        vendor: Arc<standing::Vendor>,
        workers: Vec<Worker>,
        asked_before: usize,
        stopped_at: i64,
        opened_between: (i64, i64),
        reset: Option<i64>,
    }

    /// The vendor stops the turn. Only a dated stop includes the full five-hour window.
    async fn limited(core: &Core, worker: &mut Worker, reset: Option<i64>) {
        let terminal = &worker.terminal;
        let session = &worker.launch.session;
        for (event, mut payload) in [
            ("UserPromptSubmit", json!({"prompt":"Work"})),
            ("StopFailure", json!({"error":"rate_limit"})),
        ] {
            payload["hook_event_name"] = json!(event);
            payload["session_id"] = json!(session);
            hook(&mut worker.peer, terminal, event, payload).await;
        }
        wait("the worker's own limit", || {
            let binding = adapter(core, terminal)?["binding"].clone();
            (binding["state"] == "at_limit" && binding["limit"]["resets_at"].is_null())
                .then_some(())
        })
        .await;
        if let Some(reset) = reset {
            let payload = json!({"session_id":session, "rate_limits":{"five_hour":{
                "used_percentage":100, "resets_at":reset / 1000
            }}});
            worker
                .peer
                .send(&json!({"t":"ntf", "op":"adapter.report", "args":{
                    "terminal_id":terminal["id"], "generation":terminal["generation"],
                    "source":"claude_statusline", "event":null, "payload":payload,
                    "truncated":false, "payload_bytes":payload.to_string().len()
                }}))
                .await;
            wait("the worker's named reset", || {
                let binding = adapter(core, terminal)?["binding"].clone();
                (binding["limit"]["resets_at"] == timestamp(reset)).then_some(())
            })
            .await;
        }
        idle(core, &mut worker.peer, terminal, &worker.launch).await;
    }

    // account.update schedules its own check, independently of the periodic and turn checks.
    async fn account_gate(
        core: &Core,
        owner: &mut Client,
        account: &Account,
        reset: Option<i64>,
    ) -> Option<Arc<crate::pty::tests_hook::Gate>> {
        let check = reset
            .map(|_| crate::pty::tests_hook::park_at("before account gate reads", &account.id));
        ok(&owner
            .req(
                "account.update",
                json!({
                    "account_id":account.id, "overage":"possible"
                }),
            )
            .await);
        if let (Some(reset), Some(gate)) = (reset, &check) {
            assert!(
                gate.parks_within(BOUND),
                "the update must schedule its account check"
            );
            account.reading(core, 100, reset);
        }
        check
    }

    fn finish_check(gate: &crate::pty::tests_hook::Gate, account: &Account) {
        let returned = crate::pty::tests_hook::park_at("account check returned", &account.id);
        gate.open();
        assert!(
            returned.parks_within(BOUND),
            "the account check did not finish"
        );
        returned.open();
    }

    impl Window {
        /// Start both agents before the first stop. The other account has room throughout.
        async fn reopen(keys: &[&str], dated: bool, saved_off: Option<bool>) -> Self {
            let core = Core::start_fixture(
                FakeContainment::Cgroup,
                "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
                Some(SAFE_CLAUDE_MANAGED_SETTINGS),
            );
            core.service().pty.test_queue_turn_gates();
            core.service().pty.test_park_periodic_gate_checks();
            let (mut core, vendor, mut owner, pair) = standing::with_pair(core).await;
            let mut workers = Vec::with_capacity(keys.len());
            for key in keys {
                workers.push(works(&core, &mut owner, &pair.project, &pair.first, key).await);
            }
            let reset = dated.then(|| (now() / 1000 + 3600) * 1000);
            limited(&core, &mut workers[0], reset).await;
            for worker in &mut workers[1..] {
                idle(&core, &mut worker.peer, &worker.terminal, &worker.launch).await;
            }
            if let Some(other_switches) = saved_off {
                ok(&owner
                    .req(
                        "role.recovery.set",
                        json!({
                            "role_id":workers[0].id, "authority":"ade", "expect_revision":0,
                            "on_reset":false, "on_reboot":other_switches, "on_crash":other_switches
                        }),
                    )
                    .await);
            }
            let check = account_gate(&core, &mut owner, &pair.first, reset).await;
            let closed = close(&mut owner).await;
            if let Some(check) = check {
                finish_check(&check, &pair.first);
            }
            assert_stopped(&closed, &workers.iter().collect::<Vec<_>>());
            let stopped_at = {
                let shared = core.service().store_handle().unwrap();
                let db = shared.lock().unwrap();
                let saved = db.restore_list().unwrap().unwrap();
                assert_eq!(saved.roles.len(), workers.len());
                for worker in &workers {
                    let role = worker.id.as_str().unwrap();
                    let policy = db.recovery_policy(role).unwrap();
                    assert_eq!(
                        policy
                            .as_ref()
                            .map(|p| (p.on_reset, p.on_reboot, p.on_crash)),
                        saved_off.map(|other| (false, other, other))
                    );
                    assert!(db.person_stop(role).unwrap().is_none());
                    let entry = saved.roles.iter().find(|r| r.role_id == role).unwrap();
                    assert_eq!(entry.account_id.as_deref(), Some(pair.first.id.as_str()));
                    assert!(entry.can_resume);
                    if worker.id == workers[0].id {
                        let limit = entry
                            .limit
                            .as_ref()
                            .expect("the worker stopped at its own limit");
                        assert_eq!(limit.resets_at, reset.map(timestamp));
                    }
                }
                let terminal = workers[0].terminal["id"].as_str().unwrap();
                db.generation(terminal, 1)
                    .unwrap()
                    .unwrap()
                    .ended_at
                    .unwrap()
            };
            // No answer after the stop. Keep the full reading in the dated case.
            if reset.is_none() {
                under_lock(&core, || {
                    core.db()
                        .execute(
                            "DELETE FROM account_readings WHERE account_id = ?1",
                            [&pair.first.id],
                        )
                        .unwrap();
                });
            }
            *vendor.unanswered.lock().unwrap() = Some(pair.first.home.clone());
            let asked_before = vendor.asked_of(&pair.first);
            let began = now();
            core.restart_with(|service| service.pty.test_park_periodic_gate_checks());
            drop(core.owner().await);
            let mut features = restore_features();
            features.push(NEXT_CHECK_FEATURE);
            let (owner, welcome) = core.hello(core.owner_pid, None, &features).await;
            let mut window = Self {
                core,
                owner,
                welcome,
                pair,
                vendor,
                workers,
                asked_before,
                stopped_at,
                reset,
                opened_between: (began, 0),
            };
            window.refused().await;
            window.opened_between.1 = now();
            window
        }

        async fn refused(&mut self) {
            let lines = tokio::time::timeout(BOUND, async {
                loop {
                    let status = self.owner.req("core.status", json!({})).await;
                    let result = ok(&status);
                    if result["restore_pending"].is_null()
                        && let Some(lines) = result["restore_summary"].as_array()
                        && lines.len() == self.workers.len()
                    {
                        break lines.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the whole restore summary");
            for worker in &self.workers {
                let line = lines
                    .iter()
                    .find(|line| line["role_id"] == worker.id)
                    .unwrap();
                assert_eq!(line["terminal_id"], worker.terminal["id"]);
                assert_eq!(line["generation"], 1);
                if let Some(reset) = self.reset {
                    assert_eq!(line["state"], "waiting_limit", "{line}");
                    assert_eq!(line["resets_at"], timestamp(reset), "{line}");
                } else {
                    assert_eq!(line["state"], "limit_unknown", "{line}");
                    assert!(line["resets_at"].is_null(), "{line}");
                }
            }
            let shared = self.core.service().store_handle().unwrap();
            assert!(shared.lock().unwrap().restore_list().unwrap().is_none());
            self.down("the window started an agent at the refusal");
            assert_eq!(self.questions(), usize::from(self.reset.is_none()));
        }

        fn questions(&self) -> usize {
            self.vendor.asked_of(&self.pair.first) - self.asked_before
        }

        fn down(&self, why: &str) {
            assert!(self.core.launches.try_recv().is_err(), "{why}");
            let shared = self.core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            for worker in &self.workers {
                let terminal = worker.terminal["id"].as_str().unwrap();
                assert!(db.generation(terminal, 2).unwrap().is_none(), "{why}");
            }
        }

        fn wait_of(&self, worker: &Worker) -> Option<Episode> {
            let shared = self.core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            db.open_episode(worker.id.as_str().unwrap()).unwrap()
        }

        fn waiting(&self) -> Episode {
            let worker = &self.workers[0];
            let wait = self
                .wait_of(worker)
                .expect("the window refusal must open a wait");
            assert_eq!(wait.state, EpisodeState::Waiting);
            assert_eq!(wait.terminal_id, worker.terminal["id"].as_str().unwrap());
            assert_eq!(wait.current_generation, 1);
            assert_eq!(
                wait.account_id.as_deref(),
                Some(self.pair.first.id.as_str())
            );
            assert_eq!(wait.attempts, 0);
            assert_eq!(wait.deadline_at, self.stopped_at + EIGHT_DAYS);
            wait
        }

        async fn shown_due_at(&mut self) -> i64 {
            let (tab, entry) = tab_and_summary(&mut self.owner, &self.workers[0]).await;
            assert!(
                tab["next_check_at"].is_string() && entry["next_check_at"].is_string(),
                "the line asks for a press: tab={}, summary={}",
                tab["next_check_at"],
                entry["next_check_at"]
            );
            assert!(
                self.welcome["features"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(NEXT_CHECK_FEATURE)),
                "the next check was sent without negotiating its feature"
            );
            let due = self
                .waiting()
                .due_at
                .expect("the open wait has a next check");
            assert_eq!(tab["next_check_at"], timestamp(due), "tab: {tab}");
            assert_eq!(entry["next_check_at"], timestamp(due), "summary: {entry}");
            due
        }

        async fn start(&mut self) {
            let answer = self
                .owner
                .mutation(
                    "agent.relaunch",
                    relaunch(&self.workers[0], &self.pair.first),
                    Uuid::now_v7(),
                )
                .await;
            assert_eq!(ok(&answer)["terminal"]["generation"], 2, "{answer}");
        }

        fn room(&self) {
            self.vendor.says(20, now() + FIVE_HOURS);
            *self.vendor.unanswered.lock().unwrap() = None;
        }

        /// Move just the next check. An absent wait stays absent on the old core.
        fn make_due(&self) {
            let service = self.core.service();
            let _writer = writer(&service);
            under_lock(&self.core, || {
                for worker in &self.workers {
                    self.core
                        .db()
                        .execute(
                            "UPDATE recovery_episodes SET due_at = ?2
                         WHERE role_id = ?1 AND state = 'waiting' AND closed_at IS NULL",
                            params![worker.id.as_str(), now() - 1],
                        )
                        .unwrap();
                }
            });
        }

        async fn tick(&self) {
            let service = self.core.service();
            let before = service.recovery.passes_begun();
            tokio::task::spawn_blocking(move || {
                crate::supervisor::duty::tick(&service);
                assert_eq!(service.recovery.passes_begun(), before + 1);
            })
            .await
            .unwrap();
        }

        /// Move the named reset to the past in its stored copies. Only the vendor can
        /// supply a new answer here.
        fn reset_passes(&self) {
            let reset = self.reset.unwrap();
            let at = now() - 1000;
            let service = self.core.service();
            let _writer = writer(&service);
            under_lock(&self.core, || {
                let db = self.core.db();
                let terminal = self.workers[0].terminal["id"].as_str().unwrap();
                let (was, is) = (timestamp(reset), timestamp(at));
                // The live binding clears its limit at exit. Only retained copies can match.
                db.execute(
                    "UPDATE generations SET launch = replace(launch, ?2, ?3)
                     WHERE terminal_id = ?1 AND n = 1 AND instr(launch, ?2) > 0",
                    params![terminal, was, is],
                )
                .unwrap();
                let changed = db
                    .execute(
                        "UPDATE account_readings SET reading = replace(reading, ?2, ?3)
                     WHERE account_id = ?1 AND instr(reading, ?2) > 0",
                        params![self.pair.first.id, was, is],
                    )
                    .unwrap();
                assert_eq!(changed, 1);
                db.execute(
                    "UPDATE recovery_marks SET resets_at = ?2 WHERE terminal_id = ?1 AND resets_at = ?3",
                    params![terminal, at, reset],
                ).unwrap();
                db.execute(
                    "UPDATE window_restore_limits SET resets_at = ?2 WHERE terminal_id = ?1 AND generation = 1",
                    params![terminal, is],
                ).unwrap();
                db.execute(
                    "UPDATE window_close SET restore_summary = replace(restore_summary, ?1, ?2)
                     WHERE singleton = 1",
                    params![was, is],
                )
                .unwrap();
                db.execute(
                    "UPDATE recovery_episodes SET wait_due_at = ?2, due_at = ?2
                     WHERE role_id = ?1 AND wait_due_at = ?3 AND closed_at IS NULL",
                    params![self.workers[0].id.as_str(), at, reset],
                )
                .unwrap();
            });
        }

        async fn back_once(&self, why: &str) {
            let worker = &self.workers[0];
            assert!(
                terminal_generation(&self.core, &worker.terminal, 2).is_some(),
                "{why}"
            );
            let launch = last_launch(&self.core);
            assert_resume(&launch, &self.pair.first, &worker.launch);
            assert!(
                first_message(&launch).is_none(),
                "the window return typed a line"
            );
            let next = json!({"id":worker.terminal["id"], "generation":2});
            let _peer = verified_claude(&self.core, &next, &launch, true).await;
            self.tick().await;
            assert_eq!(launch.input_bytes.load(Ordering::SeqCst), 0);
            assert_no_launch(&self.core);
            let shared = self.core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            let terminal = worker.terminal["id"].as_str().unwrap();
            assert!(db.generation(terminal, 3).unwrap().is_none());
        }

        async fn stop(&mut self) {
            let worker = &self.workers[0];
            let op = Uuid::now_v7();
            let args = json!({"role_id":worker.id, "expect_generation":1, "stop_now":true});
            let result = self.owner.mutation("agent.stop", args, op).await;
            assert_eq!(ok(&result)["terminal"]["state"], "exited", "{result}");
            let shared = self.core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            let role = worker.id.as_str().unwrap();
            assert_eq!(db.person_stop(role).unwrap().unwrap().0, op.to_string());
            assert!(db.open_episode(role).unwrap().is_none());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn room_at_the_second_look_restores_only_the_original_session() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], false, None).await;
        window.room();
        window.make_due();
        window.tick().await;
        assert_eq!(window.questions(), 2, "nobody tried again");
        window.back_once("nobody tried again").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_claude_window_retry_is_only_brought_back_until_the_person_writes() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], false, None).await;
        let worker = &window.workers[0];
        assert!(!payer_files::is_only_brought_back(
            &window.core,
            &worker.terminal
        ));

        window.room();
        window.make_due();
        window.tick().await;
        let back = terminal_generation(&window.core, &worker.terminal, 2)
            .expect("the window retry did not start Claude");
        let launch = last_launch(&window.core);
        assert_resume(&launch, &window.pair.first, &worker.launch);
        assert!(
            first_message(&launch).is_none(),
            "the window return typed a line"
        );
        let mut peer = verified_claude(&window.core, &back, &launch, true).await;
        assert!(
            payer_files::is_only_brought_back(&window.core, &back),
            "the unattended retry lost brought_back before the person wrote"
        );

        window
            .core
            .service()
            .pty
            .test_type(back["id"].as_str().unwrap(), b"Go on\r");
        let prompt = json!({"hook_event_name":"UserPromptSubmit", "prompt":"Go on",
            "session_id":launch.session});
        hook(&mut peer, &back, "UserPromptSubmit", prompt).await;
        wait("the person's write clears brought_back", || {
            (!payer_files::is_only_brought_back(&window.core, &back)).then_some(())
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_own_reset_brings_the_agent_back_only_after_fresh_room() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], true, None).await;
        window.room();
        window.tick().await;
        window.down("tried before the reset");
        assert_eq!(window.questions(), 0, "tried before the reset");
        window.reset_passes();
        window.tick().await;
        assert_eq!(window.questions(), 1, "nobody tried again after the reset");
        window.back_once("nobody tried again after the reset").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_agents_share_each_silent_look() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["one", "two"], false, None).await;
        let mut span = window.opened_between;
        for (round, minutes) in [1, 5, 15].into_iter().enumerate() {
            let waits: Vec<_> = window.workers.iter().map(|w| window.wait_of(w)).collect();
            window.tick().await;
            assert_eq!(window.questions(), round + 1, "a question before its time");
            window.make_due();
            let began = now();
            window.tick().await;
            let finished = now();
            assert_eq!(window.questions(), round + 2, "no second question");
            window.down("started without a yes");
            for (worker, prior) in window.workers.iter().zip(waits) {
                let prior = prior.expect("each agent waits for its own return");
                let due = prior.due_at.unwrap();
                let delay = minutes * MINUTE;
                assert!(
                    (span.0 + delay..=span.1 + delay).contains(&due),
                    "{prior:?}"
                );
                let next = window.wait_of(worker).unwrap();
                assert_eq!(next.id, prior.id);
                assert_eq!(next.deadline_at, prior.deadline_at);
                assert_eq!(next.attempts, 0);
                assert!(next.due_at.unwrap() > finished);
            }
            span = (began, finished);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_core_keeps_the_same_window_wait() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let prior = window.wait_of(&window.workers[0]);
        window
            .core
            .restart_with(|service| service.pty.test_park_periodic_gate_checks());
        drop(window.core.owner().await);
        window.tick().await;
        window.down("started before the next look");
        assert_eq!(window.questions(), 1);
        let after = window
            .wait_of(&window.workers[0])
            .expect("the wait is lost");
        let prior = prior.expect("the wait is lost before the second core");
        assert_eq!(after.id, prior.id);
        assert_eq!(after.due_at, prior.due_at);
        assert_eq!(after.deadline_at, prior.deadline_at);
        window.room();
        window.make_due();
        window.tick().await;
        assert_eq!(window.questions(), 2, "nobody tried again");
        window.back_once("the wait is lost").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_wait_names_the_next_check() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let first = window.shown_due_at().await;
        assert!(
            (window.opened_between.0 + MINUTE..=window.opened_between.1 + MINUTE).contains(&first)
        );
        let (mut old, welcome) = window
            .core
            .hello(window.core.owner_pid, None, &restore_features())
            .await;
        assert!(
            !welcome["features"]
                .as_array()
                .unwrap()
                .contains(&json!(NEXT_CHECK_FEATURE))
        );
        let (tab, entry) = tab_and_summary(&mut old, &window.workers[0]).await;
        assert_no_next_check(&tab, &entry);

        window.make_due();
        window.tick().await;
        assert_eq!(window.questions(), 2, "no second question");
        window.down("started without a yes");
        assert!(window.shown_due_at().await > first);
        window.stop().await;
        let (tab, entry) = tab_and_summary(&mut window.owner, &window.workers[0]).await;
        assert_no_next_check(&tab, &entry);

        let mut window = Window::reopen(&["worker"], false, None).await;
        window.shown_due_at().await;
        window.room();
        window.start().await;
        let (tab, entry) = tab_and_summary(&mut window.owner, &window.workers[0]).await;
        assert_eq!(tab["generation"], 2);
        assert_no_next_check(&tab, &entry);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_first_stop_sets_the_eight_day_deadline() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let wait = window.waiting();
        window.shown_due_at().await;
        window.make_due();
        window.tick().await;
        assert_eq!(window.questions(), 2, "no second question");
        assert_eq!(window.waiting().deadline_at, wait.deadline_at);
        // Move the whole interval into the past. Keep its length and the last look's age
        // relative to the first stop, so an extension would still be visible.
        let elapsed = wait.deadline_at - now() + 1;
        {
            let service = window.core.service();
            let _writer = writer(&service);
            under_lock(&window.core, || {
                let db = window.core.db();
                let changed = db.execute(
                    "UPDATE generations SET ended_at = ended_at - ?2 WHERE terminal_id = ?1 AND n = 1",
                    params![wait.terminal_id, elapsed],
                ).unwrap();
                assert_eq!(changed, 1);
                let changed = db
                    .execute(
                        "UPDATE recovery_episodes SET opened_at = opened_at - ?2,
                     deadline_at = deadline_at - ?2, due_at = due_at - ?2,
                     checked_at = checked_at - ?2, wait_started_at = wait_started_at - ?2
                     WHERE id = ?1 AND closed_at IS NULL",
                        params![wait.id, elapsed],
                    )
                    .unwrap();
                assert_eq!(changed, 1);
            });
        }
        let service = window.core.service();
        service.notifications.test_capture(&service);
        window.tick().await;
        window.tick().await;
        assert_eq!(window.questions(), 2, "still trying after eight days");
        window.down("still trying after eight days");
        assert!(
            window.wait_of(&window.workers[0]).is_none(),
            "still trying after eight days"
        );
        {
            let shared = window.core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            let ended = db.episode_of(&wait.role_id, 1).unwrap().unwrap();
            assert_eq!(ended.id, wait.id);
            assert_eq!(ended.state, EpisodeState::Failed);
            assert!(ended.due_at.is_none());
        }
        let (tab, entry) = tab_and_summary(&mut window.owner, &window.workers[0]).await;
        assert_no_next_check(&tab, &entry);
        assert_eq!(entry["state"], "limit_unknown");
        let title = entry["title"].as_str().unwrap().to_owned();
        let press = match crate::notifications::Language::chosen(&service) {
            crate::notifications::Language::English => "Press Start to try again",
            crate::notifications::Language::Russian => {
                "Нажмите «Запустить», чтобы попробовать ещё раз"
            }
        };
        let shown = service.notifications.test_shown();
        assert_eq!(shown.len(), 1, "one expiry notice: {shown:?}");
        let prefix = format!("{title}: ");
        assert!(
            shown
                .iter()
                .flat_map(|text| text.lines())
                .any(|line| { line.starts_with(&prefix) && line.ends_with(press) }),
            "the expired line must ask for Start: {shown:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_admitted_window_return_that_fails_sends_one_notice_and_stops_retrying() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let wait = window.waiting();
        let service = window.core.service();
        let state = &service.platform.paths.dirs().state;
        let settings_parent = state.join("agents").join(&wait.terminal_id);
        // A file at the settings directory makes the admitted launch fail before spawning.
        fs::create_dir_all(&settings_parent).unwrap();
        fs::write(settings_parent.join("2"), "taken").unwrap();
        service.notifications.test_capture(&service);
        window.room();
        window.make_due();
        window.tick().await;
        assert_eq!(window.questions(), 2, "one retry question");
        assert_no_launch(&window.core);
        assert!(window.wait_of(&window.workers[0]).is_none());
        {
            let shared = service.store_handle().unwrap();
            let db = shared.lock().unwrap();
            let generation = db.generation(&wait.terminal_id, 2).unwrap().unwrap();
            assert_eq!(generation.end_reason, Some(EndReason::SpawnFailed));
            let ended = db.episode_of(&wait.role_id, 1).unwrap().unwrap();
            assert_eq!(ended.id, wait.id);
            assert_eq!(ended.state, EpisodeState::Failed);
            assert_eq!(ended.attempts, 1);
            assert!(ended.due_at.is_none());
        }
        let (tab, entry) = tab_and_summary(&mut window.owner, &window.workers[0]).await;
        assert_no_next_check(&tab, &entry);
        let shown = service.notifications.test_shown();
        assert_eq!(shown.len(), 1, "one failed-return notice: {shown:?}");
        let resume = match crate::notifications::Language::chosen(&service) {
            crate::notifications::Language::English => "Resume it when ready.",
            crate::notifications::Language::Russian => "Возобновите его, когда нужно.",
        };
        assert!(shown[0].ends_with(resume), "{shown:?}");

        window.tick().await;
        assert_eq!(window.questions(), 2, "asked again after a failed return");
        assert_no_launch(&window.core);
        assert!(window.wait_of(&window.workers[0]).is_none());
        assert_eq!(service.notifications.test_shown(), shown);
        let shared = service.store_handle().unwrap();
        assert!(
            shared
                .lock()
                .unwrap()
                .generation(&wait.terminal_id, 3)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_persons_stop_wins_over_the_window_reset() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], true, None).await;
        window.stop().await;
        window
            .core
            .restart_with(|service| service.pty.test_park_periodic_gate_checks());
        drop(window.core.owner().await);
        window.reset_passes();
        window.room();
        window.tick().await;
        window.down("started against a person's stop");
        assert_eq!(window.questions(), 0, "asked after a person's stop");
        let shared = window.core.service().store_handle().unwrap();
        let db = shared.lock().unwrap();
        let role = window.workers[0].id.as_str().unwrap();
        assert!(db.person_stop(role).unwrap().is_some());
        assert!(db.open_episode(role).unwrap().is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_all_holds_both_agents_before_their_child_stops() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["one", "two"], false, None).await;
        let service = window.core.service();
        // The batch writes all holds before visiting the first role. Its gate is
        // consumed there, before the writer can use the same key for a recovery.
        let first = {
            let shared = service.store_handle().unwrap();
            let db = shared.lock().unwrap();
            db.roles(Some(&window.pair.project), false).unwrap()[0]
                .id
                .clone()
        };
        let gate = service.pty.park_attempt_of(&first);
        window.room();
        window.make_due();
        let batch = sends(
            &window.core,
            "project.agents.stop_all",
            json!({"project_id":window.pair.project}),
        )
        .await;
        let parked = gate.clone();
        let reached = tokio::task::spawn_blocking(move || parked.parks_within(BOUND))
            .await
            .unwrap();
        if !reached {
            gate.open();
        }
        assert!(reached, "Stop all did not reach the first child");
        let held = {
            let shared = service.store_handle().unwrap();
            let db = shared.lock().unwrap();
            window.workers.iter().all(|worker| {
                db.person_stop(worker.id.as_str().unwrap())
                    .unwrap()
                    .is_some()
            })
        };
        let before = service.recovery.passes_begun();
        let running = service.clone();
        let pass = tokio::task::spawn_blocking(move || crate::supervisor::duty::tick(&running));
        let finished = tokio::time::timeout(BOUND, pass).await;
        gate.open();
        finished
            .expect("the writer waited on a child stop")
            .unwrap();
        assert_eq!(service.recovery.passes_begun(), before + 1);
        assert!(held, "both roles must be held before either child stops");
        let (_, result) = batch.await.unwrap();
        assert_eq!(ok(&result)["failures"], json!([]), "{result}");
        window.tick().await;
        window.down("started against a person's stop");
        assert_eq!(window.questions(), 1, "asked after a person's stop");
        for worker in &window.workers {
            assert!(window.wait_of(worker).is_none());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saved_off_prevents_a_window_retry() {
        if !can_ask_claude() {
            return;
        }
        for other_switches in [false, true] {
            let window = Window::reopen(&["worker"], false, Some(other_switches)).await;
            window.room();
            window.tick().await;
            window.down("started although return is off");
            assert_eq!(window.questions(), 1, "asked although return is off");
            assert!(window.wait_of(&window.workers[0]).is_none());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_persons_start_during_the_wait_wins_once() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        window.room();
        window.start().await;
        window.tick().await;
        window.back_once("one agent, one start").await;
        assert!(window.wait_of(&window.workers[0]).is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn silence_with_possible_charges_never_starts_an_agent() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], false, None).await;
        let worker = &window.workers[0];
        let waiting = window.wait_of(worker).expect("silence must open a wait");
        assert_eq!(waiting.state, EpisodeState::Waiting);
        for round in 1..=3 {
            window.make_due();
            window.tick().await;
            window.down("started without a yes");
            assert_eq!(
                window.questions(),
                round + 1,
                "no repeated question on silence"
            );
            let next = window.wait_of(worker).expect("silence must keep the wait");
            assert_eq!(next.id, waiting.id);
            assert_eq!(next.state, EpisodeState::Waiting);
            assert_eq!(next.attempts, 0);
            assert!(next.due_at.unwrap() > now());
        }
    }

    /// The title and text of each notice of a stop that this core gave the person's desktop.
    fn stop_notices(core: &Core) -> Vec<(String, String)> {
        let service = core.service();
        let notices = service.notifications.test_desktop_notices().into_iter();
        notices
            .filter(|notice| notice.text.starts_with("Stopped"))
            .map(|notice| (notice.title, notice.text))
            .collect()
    }

    /// A reopened window whose notices the case reads.
    fn reopened(service: &Arc<Service>) {
        service.pty.test_park_periodic_gate_checks();
        service.notifications.test_capture(service);
    }

    // The gate has reserved the end, but its write is still pending when the window
    // captures running roles. The same generation must never belong to both recoveries.
    async fn close_during_gate_stop(moves: bool, full_spare: bool) {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        core.service().pty.test_park_periodic_gate_checks();
        let state = core.service().platform.paths.dirs().state.clone();
        fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
        core.service().notifications.test_capture(&core.service());
        let (mut core, vendor, mut owner, pair) = standing::with_pair(core).await;
        if moves {
            plan(
                &core,
                &pair.project,
                &[(&pair.first, None), (&pair.second, None)],
                &[],
                true,
            );
        }
        let mut worker = works(&core, &mut owner, &pair.project, &pair.first, "worker").await;
        let id = worker.terminal["id"].as_str().unwrap().to_owned();
        let reset = (now() / 1000 + 3600) * 1000;
        limited(&core, &mut worker, Some(reset)).await;
        let stopping = crate::pty::tests_hook::park_at("after gate reserves end", &id);
        let check = account_gate(&core, &mut owner, &pair.first, Some(reset))
            .await
            .unwrap();
        check.open();
        assert!(stopping.parks_within(BOUND), "gate never chose to stop");
        let closing = tokio::spawn(async move {
            let closed = close(&mut owner).await;
            (owner, closed)
        });
        let saved = wait("restore list after reserving the gate stop", || {
            core.service()
                .store_handle()?
                .lock()
                .unwrap()
                .restore_list()
                .unwrap()
        })
        .await;
        finish_check(&stopping, &pair.first);
        let (owner, closed) = closing.await.unwrap();
        assert!(saved.roles.is_empty());
        assert_stopped(&closed, &[]);
        let continuation = |core: &Core| -> Option<String> {
            core.db()
                .query_row(
                    "SELECT group_concat(state) FROM gate_continuations WHERE terminal_id = ?1",
                    [&id],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(continuation(&core).as_deref(), moves.then_some("pending"));
        let (title, label) = {
            let shared = core.service().store_handle().unwrap();
            let db = shared.lock().unwrap();
            let project = db.project(&pair.project).unwrap().unwrap().name;
            let tab = db.terminal(&id).unwrap().unwrap();
            let agent = tab.title_user.unwrap_or_else(|| "Claude Code".into());
            let account = db.account(&pair.first.id).unwrap().unwrap().account;
            (format!("{project} · {agent}"), account.label)
        };
        let why = format!("Stopped at the end of its turn: {label} reached its vendor limit. ");
        // Without moves the closing core tells the person itself. With them it leaves both the
        // choice and the notice to the next core.
        let before = stop_notices(&core);
        if moves {
            assert!(before.is_empty(), "told before the choice: {before:?}");
            if full_spare {
                pair.second.reading(&core, 100, reset);
                vendor.says(100, reset);
            }
        } else {
            let [(to, text)] = before.as_slice() else {
                panic!("the ordinary stop notice: {before:?}");
            };
            assert_eq!(*to, title);
            assert!(text.starts_with(&why), "{text}");
        }
        *vendor.unanswered.lock().unwrap() = Some(pair.first.home.clone());
        core.restart_with(reopened);
        drop(owner);
        let mut owner = core.owner().await;
        assert!(summary(&mut owner).await.is_null());
        assert_eq!(continuation(&core).as_deref(), moves.then_some("pending"));
        for _ in 0..2 {
            let service = core.service();
            tokio::task::spawn_blocking(move || {
                service.test_tick_gate_restarts();
                crate::supervisor::duty::tick(&service);
            })
            .await
            .unwrap();
            assert_eq!(continuation(&core).as_deref(), moves.then_some("settled"));
            assert_no_launch(&core);
            let shared = core.service().store_handle().unwrap();
            let rows = {
                let db = shared.lock().unwrap();
                assert!(db.restore_list().unwrap().is_none());
                assert!(db.open_episodes().unwrap().is_empty());
                db.moves_of(&id).unwrap()
            };
            if moves && !full_spare {
                let [row] = rows.as_slice() else {
                    panic!("expected just the automatic attempt at the spare: {rows:?}");
                };
                assert!(row.op_id.is_none());
                assert_eq!(row.trigger, crate::wire::accounts::MoveTrigger::Relaunch);
                assert_eq!(row.from_account_id, pair.first.id);
                assert_eq!(row.to_account_id, pair.second.id);
                assert_eq!(row.state, MoveState::Failed);
                assert!(row.outcome.is_none());
                let cause = row.failure.as_ref().expect("copy refusal");
                assert_eq!(cause.code, "not_ready");
                assert_eq!(
                    cause.details.get("reason"),
                    Some(&json!("claude_copy_approval"))
                );
            } else {
                assert!(rows.is_empty());
            }
            let told = stop_notices(&core);
            if moves {
                let [(to, text)] = told.as_slice() else {
                    panic!("ADE-1195: one stop notice after the reopen: {told:?}");
                };
                assert_eq!(*to, title);
                let service = core.service();
                let db = shared.lock().unwrap();
                let after = crate::tasks::ended::after_stop(&service, &db, &id, true).unwrap();
                assert!(after.no_account && !after.goes_on);
                let expected = crate::notifications::Stopped::Gate(
                    crate::wire::accounts::LimitGateKind::VendorLimit,
                    100,
                    &label,
                )
                .text(
                    &after,
                    &chrono::Local::now(),
                    crate::notifications::Language::English,
                );
                assert_eq!(*text, expected);
            } else {
                assert!(told.is_empty(), "the stop was told twice: {told:?}");
            }
            let tabs = owner.req("terminal.list", json!({})).await;
            let tab = ok(&tabs)["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tab| tab["id"] == id)
                .unwrap();
            assert_eq!(tab["generation"], 1);
            assert_eq!(tab["state"], "exited");
            let stop = &tab["agent"]["gate_stop"];
            assert_eq!(stop["gate"], "vendor_limit");
            assert_eq!(stop["percent"], 100);
            assert_eq!(stop["resets_at"], timestamp(reset));
        }
        drop(owner);
        core.restart_with(reopened);
        let _owner = core.owner().await;
        let service = core.service();
        tokio::task::spawn_blocking(move || service.test_tick_gate_restarts())
            .await
            .unwrap();
        assert_no_launch(&core);
        let told = stop_notices(&core);
        assert!(
            told.is_empty(),
            "ADE-1195: told after the next restart: {told:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn closing_during_a_gate_stop_keeps_the_limit_without_automatic_moves() {
        if can_ask_claude() {
            close_during_gate_stop(false, false).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn closing_during_an_automatic_gate_stop_settles_the_continuation_once() {
        if can_ask_claude() {
            close_during_gate_stop(true, true).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn closing_during_a_gate_stop_tells_once_when_copy_to_the_spare_needs_approval() {
        if can_ask_claude() {
            close_during_gate_stop(true, false).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_named_future_reset_prevents_an_early_try() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], true, None).await;
        let worker = &window.workers[0];
        let wait = window
            .wait_of(worker)
            .expect("the named future reset must open a wait");
        assert_eq!(wait.state, EpisodeState::Waiting);
        assert_eq!(wait.due_at, window.reset);
        assert_eq!(wait.attempts, 0);
        window.room();
        window.pair.first.reading_at(
            &window.core,
            20,
            window.reset.unwrap(),
            window.stopped_at - 1,
        );
        window.tick().await;
        window.down("tried before the reset");
        assert_eq!(window.questions(), 0, "tried before the reset");
        let next = window
            .wait_of(worker)
            .expect("the future reset must keep waiting");
        assert_eq!(next.id, wait.id);
        assert_eq!(next.state, EpisodeState::Waiting);
        assert_eq!(next.due_at, wait.due_at);
        assert_eq!(next.attempts, 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fresh_room_brings_back_the_same_session_before_a_named_reset() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], true, None).await;
        let waiting = window.waiting();
        let reset = window.reset.unwrap();
        assert_eq!(waiting.due_at, Some(reset));
        let checked = waiting
            .checked_at
            .expect("the window recorded its first check");
        let at = wait("an independent reading after the stop", || {
            let at = now();
            (at > checked.max(window.stopped_at)).then_some(at)
        })
        .await;
        assert!(at < reset);
        // An independent account update supplied the room. The vendor still stays silent
        // if asked by the window.
        window.pair.first.reading_at(&window.core, 20, reset, at);
        window.tick().await;
        assert_eq!(window.questions(), 0, "the window asked before the reset");
        window
            .back_once("fresh room did not bring the agent back before the reset")
            .await;
        assert!(now() < reset);
        assert_eq!(window.questions(), 0, "the window asked before the reset");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn early_room_refusal_is_reconsidered_only_after_the_account_changes() {
        if !can_ask_claude() {
            return;
        }
        let window = Window::reopen(&["worker"], true, None).await;
        let waiting = window.waiting();
        let reset = window.reset.unwrap();
        assert_eq!(waiting.due_at, Some(reset));
        assert_eq!(waiting.wait_due_at, Some(reset));
        holds::write_hold(&holds::store(&window.core), &window.pair.first.id, reset);
        let plans = || {
            window
                .core
                .trace
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|event| event.stage == ade_platform::Stage::Core("window_close.retry_plan"))
                .count()
        };
        let before = plans();
        let mut checked = waiting
            .checked_at
            .expect("the window recorded its first check");
        for expected in 1..=2 {
            let at = wait("a reading newer than the last check", || {
                let at = now();
                (at > checked.max(window.stopped_at)).then_some(at)
            })
            .await;
            assert!(at < reset);
            window.pair.first.reading_at(&window.core, 20, reset, at);
            window.tick().await;
            assert_eq!(
                plans() - before,
                expected,
                "fresh room must be planned once"
            );
            for _ in 0..3 {
                window.tick().await;
            }
            assert_eq!(
                plans() - before,
                expected,
                "unchanged room was planned again before the reset"
            );
            window.down("started an agent on a held account");
            assert_eq!(window.questions(), 0, "the window asked before the reset");
            let current = window.waiting();
            assert_eq!(current.id, waiting.id);
            assert_eq!(current.due_at, waiting.due_at);
            assert_eq!(current.wait_due_at, waiting.wait_due_at);
            assert_eq!(current.probe, waiting.probe);
            checked = current
                .checked_at
                .expect("the refusal must record the check");
            assert!(checked >= at, "the refusal kept the previous check time");
        }
    }

    struct PausedRetry {
        gate: Arc<crate::pty::tests_hook::Gate>,
        pass: tokio::task::JoinHandle<()>,
    }

    impl PausedRetry {
        async fn after_room_is_chosen(window: &Window) -> Self {
            window.waiting();
            window.room();
            window.make_due();
            let service = window.core.service();
            let role = window.workers[0].id.as_str().unwrap();
            let gate = service.pty.park_window_retry_choice(role);
            let before = service.recovery.passes_begun();
            let running = service.clone();
            let pass = tokio::task::spawn_blocking(move || {
                crate::supervisor::duty::tick(&running);
                assert_eq!(running.recovery.passes_begun(), before + 1);
            });
            let paused = Self { gate, pass };
            let waiting = paused.gate.clone();
            assert!(
                tokio::task::spawn_blocking(move || waiting.parks_within(BOUND))
                    .await
                    .unwrap(),
                "the automatic retry never chose room"
            );
            assert_eq!(window.questions(), 2, "the retry must ask for fresh room");
            let account = service
                .store_handle()
                .unwrap()
                .lock()
                .unwrap()
                .account(&window.pair.first.id)
                .unwrap()
                .unwrap();
            assert_eq!(
                service.start_verdict(&account),
                crate::wire::accounts::LimitVerdict::Room
            );
            window.down("the automatic retry started before the pause");
            paused
        }

        async fn release(mut self) {
            self.gate.open();
            tokio::time::timeout(BOUND, &mut self.pass)
                .await
                .expect("the automatic retry did not finish after release")
                .unwrap();
        }
    }

    impl Drop for PausedRetry {
        fn drop(&mut self) {
            self.gate.open();
        }
    }

    fn assert_no_automatic_intent(window: &Window, why: &str) {
        use crate::wire::agents::RecoveryHistoryKind;

        let shared = window.core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let role = window.workers[0].id.as_str().unwrap();
        let (history, more) = store.recovery_history(role, 0, 100).unwrap();
        assert!(!more, "incomplete recovery history");
        assert!(
            history
                .iter()
                .all(|entry| entry.kind != RecoveryHistoryKind::Attempt),
            "{why}: {history:?}"
        );
    }

    enum RetryPayerChange {
        WorkspaceKey,
        StoredSignIn,
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_key_named_after_planning_refuses_the_window_retry_once() {
        retry_refuses_a_changed_payer(RetryPayerChange::WorkspaceKey).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stored_key_after_planning_refuses_the_window_retry_once() {
        retry_refuses_a_changed_payer(RetryPayerChange::StoredSignIn).await;
    }

    async fn retry_refuses_a_changed_payer(change: RetryPayerChange) {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let waiting = window.waiting();
        let service = window.core.service();
        let shared = service.store_handle().unwrap();
        service.notifications.test_capture(&service);
        window.room();
        window.make_due();
        let gate = crate::pty::tests_hook::park_at(
            "after the window retry launch plan",
            &waiting.terminal_id,
        );
        let before = service.recovery.passes_begun();
        let running = service.clone();
        let pass = tokio::task::spawn_blocking(move || {
            crate::supervisor::duty::tick(&running);
            assert_eq!(running.recovery.passes_begun(), before + 1);
        });
        let paused = PausedRetry { gate, pass };
        let gate = paused.gate.clone();
        assert!(
            tokio::task::spawn_blocking(move || gate.parks_within(BOUND))
                .await
                .unwrap(),
            "the automatic retry never prepared a launch"
        );
        assert_eq!(window.questions(), 2, "one retry question");
        window.down("the retry launched before the payer changed");
        let stored_reading_cleared = {
            let mut db = shared.lock().unwrap();
            let mut account = db.account(&window.pair.first.id).unwrap().unwrap();
            assert!(!account.account.has_no_plan());
            assert_eq!(
                service.start_verdict(&account),
                crate::wire::accounts::LimitVerdict::Room
            );
            match change {
                RetryPayerChange::WorkspaceKey => {
                    let settings = db
                        .terminal(&waiting.terminal_id)
                        .unwrap()
                        .unwrap()
                        .cwd_canonical
                        .as_path()
                        .join(".claude");
                    fs::create_dir_all(&settings).unwrap();
                    fs::write(
                        settings.join("settings.json"),
                        r#"{"apiKeyHelper":"fixture-helper"}"#,
                    )
                    .unwrap();
                    false
                }
                RetryPayerChange::StoredSignIn => {
                    use crate::wire::accounts::SignInState;

                    let at = now();
                    let mut sign_in = account.account.sign_in.clone();
                    sign_in.state = SignInState::SignedIn;
                    sign_in.method = Some("api_key".into());
                    sign_in.checked_at = Some(timestamp(at));
                    assert!(db.save_account_sign_in(&mut account, sign_in, at).unwrap());
                    let stored = db.account(&window.pair.first.id).unwrap().unwrap();
                    assert!(
                        stored.account.has_no_plan(),
                        "the stored payer did not change"
                    );
                    stored.account.limits.is_none()
                }
            }
        };

        paused.release().await;
        match change {
            RetryPayerChange::WorkspaceKey => {
                window.down("the unattended retry started after the workspace named a key");
            }
            RetryPayerChange::StoredSignIn => {
                window.down("the unattended retry started after the stored sign-in named a key");
            }
        }
        assert_no_automatic_intent(&window, "the key must be refused before admission");
        assert!(
            window.wait_of(&window.workers[0]).is_none(),
            "the billing refusal left a wait open, stored reading cleared: {stored_reading_cleared}"
        );
        {
            let db = shared.lock().unwrap();
            let ended = db.episode_of(&waiting.role_id, 1).unwrap().unwrap();
            assert_eq!(ended.id, waiting.id);
            assert_eq!(ended.state, EpisodeState::Failed);
            assert_eq!(ended.attempts, 0);
            assert_eq!(ended.reason.as_deref(), Some("billing_route"));
            assert!(ended.due_at.is_none());
        }
        let (tab, entry) = tab_and_summary(&mut window.owner, &window.workers[0]).await;
        assert_no_next_check(&tab, &entry);
        let shown = service.notifications.test_shown();
        assert_eq!(shown.len(), 1, "one billing refusal notice: {shown:?}");
        let (billing, resume) = match crate::notifications::Language::chosen(&service) {
            crate::notifications::Language::English => (
                "subscription billing could not be verified",
                "Resume it when ready.",
            ),
            crate::notifications::Language::Russian => (
                "не удалось подтвердить оплату по подписке",
                "Возобновите его, когда нужно.",
            ),
        };
        assert!(
            shown[0].contains(billing) && shown[0].ends_with(resume),
            "{shown:?}"
        );

        window.tick().await;
        assert_eq!(
            window.questions(),
            2,
            "asked again after the billing refusal"
        );
        window.down("retried after the billing refusal");
        assert!(window.wait_of(&window.workers[0]).is_none());
        assert_eq!(service.notifications.test_shown(), shown);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_persons_stop_after_room_is_chosen_prevents_admission() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let paused = PausedRetry::after_room_is_chosen(&window).await;
        // stop checks that this operation's hold is already in the store.
        tokio::time::timeout(BOUND, window.stop())
            .await
            .expect("Stop could not finish while the automatic retry was paused");
        paused.release().await;
        window.down("started against a person's stop");
        assert_no_automatic_intent(&window, "wrote a new intent after a person's stop");
        let shared = window.core.service().store_handle().unwrap();
        let db = shared.lock().unwrap();
        let role = window.workers[0].id.as_str().unwrap();
        assert!(db.person_stop(role).unwrap().is_some());
        assert!(db.open_episode(role).unwrap().is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_persons_start_after_room_is_chosen_is_the_only_start() {
        if !can_ask_claude() {
            return;
        }
        let mut window = Window::reopen(&["worker"], false, None).await;
        let paused = PausedRetry::after_room_is_chosen(&window).await;
        let worker = &window.workers[0];
        let op = Uuid::now_v7();
        let answer = tokio::time::timeout(
            BOUND,
            window
                .owner
                .mutation("agent.relaunch", relaunch(worker, &window.pair.first), op),
        )
        .await
        .expect("Start could not finish while the automatic retry was paused");
        assert_eq!(ok(&answer)["terminal"]["generation"], 2, "{answer}");
        paused.release().await;
        window.back_once("one agent, one start").await;
        assert_no_automatic_intent(&window, "one agent, one start");
        assert!(window.wait_of(worker).is_none());
        let shared = window.core.service().store_handle().unwrap();
        let db = shared.lock().unwrap();
        let terminal = worker.terminal["id"].as_str().unwrap();
        let generation = db.generation(terminal, 2).unwrap().unwrap();
        assert_eq!(generation.op_id, Some(op));
    }
}

/// A supported sign-in probe stays open on the same connection while the window stops its agents.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_codex_sign_in_probe_does_not_keep_the_window_from_stopping_agents() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let held = Arc::new(Hung::default());
    let server = held.clone();
    let codex = core.root.path().join("bin").join("codex");
    core.machine.register_program(
        codex,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
            } else if args.last().is_some_and(|last| last == "app-server") {
                let mut buffer = Vec::new();
                while let Some(request) = protocol_line(&ctx, &mut buffer) {
                    let result = match request["method"].as_str() {
                        Some("initialize") => json!({"userAgent":"fixture"}),
                        Some("account/read") => {
                            if !server.lets_go(&ctx, false) {
                                return;
                            }
                            json!({"requiresOpenaiAuth":true,
                                "account":{"type":"chatgpt","planType":"plus"}})
                        }
                        _ => continue,
                    };
                    let answer = json!({"id":request["id"],"result":result});
                    if ctx.write_out(format!("{answer}\n").as_bytes()).is_err() {
                        return;
                    }
                }
            }
        }),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    held.holds.store(true, Ordering::Release);
    let checking = sends(
        &core,
        "account.create",
        json!({"client":"codex","kind":"subscription","label":"held","overage":"none"}),
    )
    .await;
    wait("Codex to hold account/read", || {
        held.asked.load(Ordering::Acquire).then_some(())
    })
    .await;

    assert_stopped(&close(&mut owner).await, &[&worker]);
    assert!(terminal_generation(&core, &worker.terminal, 1).is_none());
    assert!(!checking.is_finished());
    assert!(!held.cut_off.load(Ordering::Acquire));
    ok(&owner.req("core.cancel_window_close", json!({})).await);
    assert_back_once(&core, &worker, &pair.first);

    held.holds.store(false, Ordering::Release);
    let (_, created) = checking.await.unwrap();
    let id = &ok(&created)["account"]["id"];
    let listed = owner.req("account.list", json!({})).await;
    let account = ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["id"] == *id)
        .unwrap();
    assert_eq!(account["sign_in"]["state"], "signed_in");
}
