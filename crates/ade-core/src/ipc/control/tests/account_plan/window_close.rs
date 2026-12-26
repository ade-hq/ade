//! The person closes the window with a stop of all agents while something else goes on in the core
//! (docs/contracts/core-ipc.md 4.10).
use super::*;

/// The close lets the requests under way go on for two seconds before it stops the agents.
const NOT_YET: Duration = Duration::from_secs(1);

/// A client that is asked about its limits and does not answer.
#[derive(Default)]
struct Hung {
    holds: AtomicBool,
    asked: AtomicBool,
    cut_off: AtomicBool,
}

impl Hung {
    /// From here on the core's Claude Code hangs whenever `holds` is set.
    fn claude(core: &mut Core) -> Arc<Self> {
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
                    // One account's client can hang here too, where a case says so.
                    let hangs = home
                        .as_ref()
                        .is_some_and(|home| home.join("hangs").exists());
                    if hangs && !state.lets_go(&ctx) {
                        return;
                    }
                    let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if claude_answers::asked(&args) {
                    if state.lets_go(&ctx) {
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
    fn lets_go(&self, ctx: &ProcCtx) -> bool {
        while self.holds.load(Ordering::Acquire) {
            self.asked.store(true, Ordering::Release);
            if matches!(
                ctx.next_event(false, Duration::from_millis(20)),
                Ok(Event::Signal(_)) | Err(_)
            ) {
                self.cut_off.store(true, Ordering::Release);
                return false;
            }
        }
        true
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

/// Event: adehq was closed with its agents, and somebody has signed the account in with a key
/// outside it since. With its window open again no agent comes back on that key, nor while the
/// client does not say who is signed in. With the plan every agent does, after one question. Nor on a
/// key put in while the start waited after the client's word: there it is asked again, or not made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_window_starts_no_key_that_only_the_client_knows() {
    for (method, states, waits, asks) in [
        ("api_key", ["paid_key"; 2], vec![], 1),
        ("silent", ["sign_in_unknown"; 2], vec![], 1),
        ("claude.ai", ["continued"; 2], vec![], 1),
        // The second agent looks at what the first one has heard.
        ("claude.ai>api_key", ["paid_key"; 2], vec![0, 10_000], 2),
    ] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        // The settings of an organisation: adehq never asks there for the limits.
        fs::write(pair.first.home.join("remote-settings.json"), "{}").unwrap();
        let mut workers = Vec::new();
        for key in ["one", "two"] {
            workers.push(rests(&core, &mut owner, &pair.project, &pair.first, key).await);
        }
        let closed = close(&mut owner).await;
        assert_stopped(&closed, &workers.iter().collect::<Vec<_>>());
        assert_no_launch(&core);
        fs::write(pair.first.home.join("auth-method"), method).unwrap();
        let asked = pair.first.home.join("asked");
        fs::write(&asked, "").unwrap();
        let later = waits.into_iter().map(|ms| (pair.first.id.clone(), ms));
        crate::supervisor::duty::LATER.lock().unwrap().extend(later);

        core.restart();
        let mut owner = core.owner().await;
        let summary = summary(&mut owner).await;
        // The new core has settled the list once it answers, and a start is told right away.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let started = core.launches.try_iter().count();
        let questions = fs::read(&asked).unwrap().len();
        eprintln!(
            "ran: a reopened window, the client says {method}: {started} started, \
             asked {questions}, {summary}"
        );
        assert_eq!(
            started,
            if method == "claude.ai" { 2 } else { 0 },
            "{method}"
        );
        assert_eq!(summary.as_array().unwrap().len(), 2, "{summary}");
        let found: Vec<_> = (summary.as_array().unwrap().iter())
            .map(|one| one["state"].as_str().unwrap())
            .collect();
        assert_eq!(found, states, "{summary}");
        assert_eq!(questions, asks, "{method}");
    }
}

/// Event: the person named the account as paid by a key, and adehq opens again with an agent on it.
/// The person knows what it costs, so it comes back as before, and nobody asks its silent client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_window_brings_an_agent_back_where_the_person_named_the_key() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fs::write(pair.first.home.join("remote-settings.json"), "{}").unwrap();
    let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
    assert_stopped(&close(&mut owner).await, &[&worker]);
    let paid = "UPDATE accounts SET kind = 'api_key', limit_ceiling_percent = NULL WHERE id = ?1";
    assert_eq!(core.db().execute(paid, [&pair.first.id]).unwrap(), 1);
    fs::write(pair.first.home.join("auth-method"), "silent").unwrap();
    let asked = pair.first.home.join("asked");
    fs::write(&asked, "").unwrap();

    core.restart();
    let mut owner = core.owner().await;
    let summary = summary(&mut owner).await;
    let questions = fs::read(&asked).unwrap().len();
    eprintln!("ran: a reopened window, the person named the key: asked {questions}, {summary}");
    assert_eq!(summary[0]["state"], "continued", "{summary}");
    assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    assert_eq!(questions, 0);
}

/// Event: adehq opens again with an agent on each of two accounts, and the client of the first one
/// hangs when it is asked who is signed in. The other agent comes back meanwhile, and the first one
/// once its own client has answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_hangs_keeps_only_its_own_agents_from_coming_back() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let hung = Hung::claude(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // The settings of an organisation: adehq never asks there for the limits.
    for account in [&pair.first, &pair.second] {
        fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    }
    let waits = rests(&core, &mut owner, &pair.project, &pair.first, "waits").await;
    let free = rests(&core, &mut owner, &pair.project, &pair.second, "free").await;
    assert_stopped(&close(&mut owner).await, &[&waits, &free]);
    fs::write(pair.first.home.join("hangs"), "").unwrap();
    hung.holds.store(true, Ordering::Release);

    core.restart();
    let first = core.launches.recv_timeout(BOUND).expect("a launch");
    let cut_off = hung.cut_off.load(Ordering::Acquire);
    eprintln!("ran: one hanging client of two, cut off before the first start: {cut_off}");
    assert!(!cut_off, "the start waited for the other account");
    assert_resume(&first, &pair.second, &free.launch);
    wait("the client that hangs", || {
        hung.asked.load(Ordering::Acquire).then_some(())
    })
    .await;
    assert_no_launch(&core);

    hung.holds.store(false, Ordering::Release);
    assert_back_once(&core, &waits, &pair.first);
    let mut owner = core.owner().await;
    let summary = summary(&mut owner).await;
    for one in summary.as_array().unwrap() {
        assert_eq!(one["state"], "continued", "{summary}");
    }
}
