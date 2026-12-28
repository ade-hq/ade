//! Agents that go on under their own account after a restart of adehq: one answer of the client
//! serves them all (docs/contracts/accounts.md 5.3), also when it does not say when its numbers
//! were given (4.4).
use super::*;
use claude_answers::Limits;

mod in_settings;
mod scoped_payer;
mod signed_in_since;

/// How old the numbers of an answer are.
#[derive(Clone, Copy)]
enum Told {
    Ago(i64),
    /// Fresh numbers with explicit confirmation that extra usage is off.
    ExtraUsageOff,
    /// The client does not say it.
    Undated,
    /// Nobody is signed in with a plan.
    Nobody,
}

struct HeldAnswer {
    home: PathBuf,
    asked: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
}

/// A client that stays in its folder after the answer, as one that can be renewing the sign-in
/// does, until its input is closed or it is let go.
struct Stays {
    five_hour: (u64, i64),
    told: Told,
    goes: AtomicBool,
    /// It has taken a question and does not answer yet.
    silent: AtomicBool,
    asked: AtomicUsize,
    received: AtomicUsize,
    /// How often it was asked for the status of its sign-in.
    status: AtomicUsize,
    /// Who it says is signed in, or "silent".
    method: Mutex<&'static str>,
    held_answer: Mutex<Option<HeldAnswer>>,
}

impl Stays {
    fn install(core: &mut Core, five_hour: (u64, i64), told: Told) -> Arc<Self> {
        let client = Arc::new(Self {
            five_hour,
            told,
            goes: AtomicBool::new(false),
            silent: AtomicBool::new(false),
            asked: AtomicUsize::new(0),
            received: AtomicUsize::new(0),
            status: AtomicUsize::new(0),
            method: Mutex::new("claude.ai"),
            held_answer: Mutex::new(None),
        });
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let double = client.clone();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        double.status.fetch_add(1, Ordering::SeqCst);
                        let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        let method = *double.method.lock().unwrap();
                        if method == "silent" {
                            return;
                        }
                        let status = json!({"authMethod": method, "subscriptionType": "pro",
                                            "configDirectory": home.map(PathBuf::from)});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                    }
                    ["mcp", "serve"] => {
                        claude_answers::request_until(&ctx, || double.goes.load(Ordering::SeqCst));
                    }
                    ["--safe-mode", ..] => double.answers(&ctx),
                    _ => {
                        let session = args
                            .windows(2)
                            .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                            .unwrap()[1]
                            .clone();
                        let launch = Launch {
                            pid: ctx.pid(),
                            env: ctx.environment().clone(),
                            session,
                            args,
                            input_bytes: Default::default(),
                        };
                        send.send(launch).unwrap();
                        while let Ok(event @ (Event::Input(_) | Event::Tick | Event::Resize(_))) =
                            ctx.next_event(true, BOUND)
                        {
                            if matches!(event, Event::Input(text) if text.trim_ascii() == b"exit") {
                                ctx.exit(1);
                                return;
                            }
                        }
                    }
                }
            }),
        );
        client
    }

    fn answers(&self, ctx: &ProcCtx) {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let held = {
            let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
            let mut pending = self.held_answer.lock().unwrap();
            if pending
                .as_ref()
                .is_some_and(|answer| Some(answer.home.as_os_str()) == home)
            {
                pending.take()
            } else {
                None
            }
        };
        if let Some(held) = held {
            if held.asked.send(()).is_ok() && held.release.recv_timeout(BOUND).is_ok() {
                claude_answers::nobody(ctx);
            }
            return;
        }
        let ago = match self.told {
            Told::Ago(ago) => ago,
            Told::Undated | Told::ExtraUsageOff => 0,
            Told::Nobody => return claude_answers::nobody(ctx),
        };
        let Some(request) = claude_answers::request(ctx) else {
            return;
        };
        self.received.fetch_add(1, Ordering::SeqCst);
        while self.silent.load(Ordering::SeqCst) {
            if ctx.sleep(Duration::from_millis(20)).is_err() {
                return;
            }
        }
        let limits = Limits {
            given: now() - ago,
            five_hour: self.five_hour,
            seven_day: None,
        };
        let (good, mut kept) = if matches!(self.told, Told::ExtraUsageOff) {
            super::super::extra_usage::recorded_claude_reply(limits, json!(false))
        } else {
            limits.told()
        };
        if matches!(self.told, Told::Undated) {
            kept.as_object_mut().unwrap().remove("fetchedAtMs");
        }
        claude_answers::keep(ctx, kept);
        claude_answers::reply(ctx, &request, good);
        while !self.goes.load(Ordering::SeqCst) {
            let next = ctx.next_event(true, Duration::from_millis(20));
            if matches!(next, Ok(Event::Eof | Event::Signal(_)) | Err(_)) {
                return;
            }
        }
    }

    /// Its client leaves. An ordered stop of the core would wait for it.
    fn leaves(&self, core: &Core) {
        self.goes.store(true, Ordering::SeqCst);
        assert!(core.service().accounts.folders.wait_idle(BOUND));
        self.goes.store(false, Ordering::SeqCst);
    }
}

/// An idle agent on this account that comes back by itself after these stops.
async fn idle_role(
    core: &Core,
    owner: &mut Client,
    (project, account): (&str, &Account),
    key: &str,
    after: &[&str],
) -> Role {
    let (started, launch) = core
        .launch(owner, project, &account.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(owner, &role, "ade", after, 0).await;
    role
}

/// The next agent that the core brings back: which one of `roles`, and its new generation.
async fn comes_back(core: &Core, roles: &[Role]) -> (usize, Role) {
    let launch = last_launch(core);
    let known = roles.iter().position(|role| {
        let resumed = launch.args.iter().any(|arg| arg == "--resume");
        resumed && role.launch.session == launch.session
    });
    let known = known.expect("a session that ran before");
    let mut terminal = roles[known].terminal.clone();
    terminal["generation"] = json!(terminal["generation"].as_u64().unwrap() + 1);
    let peer = verified_claude(core, &terminal, &launch, true).await;
    let role = Role {
        id: roles[known].id.clone(),
        terminal,
        launch,
        peer,
    };
    (known, role)
}

/// A field of the recovery of this role that is open.
fn recovery<T: rusqlite::types::FromSql>(core: &Core, role: &Role, field: &str) -> Option<T> {
    let open =
        format!("SELECT {field} FROM recovery_episodes WHERE role_id = ?1 AND closed_at IS NULL");
    let id = role.id.as_str();
    core.db().query_row(&open, [id], |row| row.get(0)).ok()?
}

async fn waits_with(core: &Core, role: &Role, reason: &str) {
    wait("the recovery to wait", || {
        (recovery::<String>(core, role, "wait_reason")? == reason).then_some(())
    })
    .await;
}

/// Numbers of ten minutes ago, which show no room by themselves.
fn old_figures(db: &Connection, account: &Account, reset: i64) {
    figures(db, account, reset, 10 * MINUTE);
}

fn figures(db: &Connection, account: &Account, reset: i64, ago: i64) {
    let read_at = now() - ago;
    let reading = json!({
        "source": "claude_usage_control", "read_at": timestamp(read_at), "verdict": "room",
        "windows": [{"name": "five_hour", "used_percent": 20, "resets_at": timestamp(reset),
                     "window_minutes": 300, "reached": false}],
    });
    let saved = db.execute(
        "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
        params![account.id, reading.to_string(), read_at],
    );
    assert_eq!(saved.unwrap(), 1);
}

/// The core stops, `change` is saved, and the core starts again.
async fn restarts_after(core: &mut Core, change: impl FnOnce(&Connection)) -> Client {
    let saved = core.db().path().unwrap().to_owned();
    stop_core(core);
    change(&Connection::open(saved).unwrap());
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let settings = core.program_files.as_deref();
    let next = core.machine.another_instance();
    let (service, thread) = Core::serve(next, &bin, settings, false, None);
    core.service = service;
    core.thread = Some(thread);
    core.owner().await
}

/// Event: an update of Claude Code has renamed the field with the time, and adehq is restarted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_go_on_after_a_restart_by_numbers_without_a_time() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Undated);
    let on = (pair.project.as_str(), &pair.first);
    let mut roles = Vec::new();
    for key in ["one", "two"] {
        roles.push(idle_role(&core, &mut owner, on, key, &["reboot"]).await);
    }
    let change = |db: &Connection| old_figures(db, &pair.first, reset);
    let mut owner = restarts_after(&mut core, change).await;
    let before = stored(&core, &pair.first)["read_at"].clone();

    // The client is still in the folder when the second one starts.
    let one = comes_back(&core, &roles).await;
    let other = comes_back(&core, &roles).await;
    assert_ne!(one.0, other.0);
    assert_eq!(client.asked.load(Ordering::SeqCst), 1);

    // Nothing of the answer is stored, and it lets nobody else start.
    let after = stored(&core, &pair.first);
    assert_eq!(after["read_at"], before);
    assert_eq!(after["windows"][0]["used_percent"].as_f64(), Some(20.0));
    let start = json!({
        "project_id": pair.project, "role": {"key": "new", "title": "new"},
        "client": "claude_code", "account_id": pair.first.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let refused = owner.mutation("agent.start", start, Uuid::now_v7()).await;
    let reason = &refused["error"]["details"]["reason"];
    assert_eq!(reason, "vendor_limit_unknown", "{refused}");
    assert_no_launch(&core);
    client.leaves(&core);
}

/// Event: one agent came to its limit and another one was stopped at the ceiling of its account
/// while the recovery of the last restart still watched them, and adehq is restarted again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_brings_back_no_agent_that_waited_at_a_bound() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Undated);
    let (first, second) = (
        (pair.project.as_str(), &pair.first),
        (pair.project.as_str(), &pair.second),
    );
    let after = &["reboot", "reset"];
    let roles = [
        idle_role(&core, &mut owner, first, "limited", after).await,
        idle_role(&core, &mut owner, first, "works", after).await,
        idle_role(&core, &mut owner, second, "stopped", after).await,
    ];
    under_lock(&core, || {
        pair.first.reading(&core, 20, reset);
        pair.second.reading(&core, 20, reset);
    });
    core.restart();
    let _owner = core.owner().await;
    let mut up = Vec::new();
    for _ in &roles {
        up.push(comes_back(&core, &roles).await);
    }
    up.sort_by_key(|(known, _)| *known);
    let mut up: Vec<Role> = up.into_iter().map(|(_, role)| role).collect();
    for role in &up {
        wait("the watch of the recovery", || {
            (recovery::<String>(&core, role, "state")? == "watching").then_some(())
        })
        .await;
    }

    let [limited, works, stopped] = &mut up[..] else {
        panic!("three agents");
    };
    let prompt = json!({"prompt": "Fix the build"});
    limited.reports("UserPromptSubmit", prompt).await;
    let cut = json!({"error": "rate_limit"});
    limited.reports("StopFailure", cut).await;
    wait("the limit", || {
        (limited.state(&core) == "at_limit").then_some(())
    })
    .await;
    for role in [works, stopped] {
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    }
    under_lock(&core, || {
        let bound = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
        assert_eq!(core.db().execute(bound, [&pair.second.id]).unwrap(), 1);
        pair.second.reading(&core, 60, reset);
    });
    check_gates(&core, &pair.project);
    wait("the stop at the ceiling", || {
        let runs = terminal_generation(&core, &up[2].terminal, 2).is_some();
        (!runs).then_some(())
    })
    .await;

    client.leaves(&core);
    // The person has taken the ceiling away meanwhile, and every recovery looks at once.
    let _owner = restarts_after(&mut core, |db| {
        old_figures(db, &pair.first, reset);
        old_figures(db, &pair.second, reset);
        let none = "UPDATE accounts SET limit_ceiling_percent = NULL";
        db.execute(none, []).unwrap();
        let due = "UPDATE recovery_episodes SET due_at = 0 WHERE state = 'waiting'";
        db.execute(due, []).unwrap();
    })
    .await;
    let (known, _role) = comes_back(&core, &up).await;
    assert_eq!(known, 1);
    for role in [&up[0], &up[2]] {
        waits_with(&core, role, "reading").await;
        // The recovery is still the one of the first restart.
        assert_eq!(
            recovery::<String>(&core, role, "cause").as_deref(),
            Some("reboot")
        );
    }
    assert_no_launch(&core);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_in_flight_during_an_orderly_stop_leaves_the_return_to_the_next_core() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Undated);
    let role = idle_role(
        &core,
        &mut owner,
        (&pair.project, &pair.first),
        "worker",
        &["reboot"],
    )
    .await;
    pair.first.reading(&core, 20, reset);
    core.restart();
    let _owner = core.owner().await;
    let (_, watched) = comes_back(&core, &[role]).await;
    wait("the running attempt to be watched", || {
        (recovery::<String>(&core, &watched, "state")? == "watching").then_some(())
    })
    .await;
    client.leaves(&core);

    // Hold one already-admitted watch before its store read. Let the actual core shutdown
    // write the drain and finish generation 2 before that watch reads it.
    let (parked, watching) = mpsc::sync_channel(1);
    let (release, held) = mpsc::channel();
    core.service().recovery.pause_next_watch(move || {
        parked.send(()).unwrap();
        let _ = held.recv();
    });
    watching.recv_timeout(BOUND).expect("the watch parked");
    let db = core.db();
    let terminal = watched.terminal["id"].as_str().unwrap().to_owned();
    let released = tokio::spawn(async move {
        wait("the orderly drain and the generation's end", move || {
            db.query_row(
                "SELECT 1 FROM generations g JOIN recovery_drains d
                   ON d.terminal_id = g.terminal_id AND d.generation = g.n
                 WHERE g.terminal_id = ?1 AND g.n = 2 AND g.end_reason = 'core_stop'",
                [&terminal],
                |_| Ok(()),
            )
            .ok()
        })
        .await;
        release.send(()).expect("the old watch is still held");
    });

    let mut after_watch: Option<(String, Option<String>)> = None;
    let owner = restarts_after(&mut core, |db| {
        after_watch = Some(
            db.query_row(
                "SELECT state, reason FROM recovery_episodes WHERE role_id = ?1",
                [watched.id.as_str().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap(),
        );
        figures(db, &pair.first, reset, 0);
    })
    .await;
    released.await.unwrap();
    assert_eq!(
        after_watch,
        Some(("watching".into(), None)),
        "the old core must leave the episode open for restart"
    );
    let (_, returned) = comes_back(&core, &[watched]).await;
    assert_eq!(returned.terminal["generation"], 3);
    drop(owner);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_client_answer_during_an_orderly_stop_leaves_the_episode_open() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    let role = idle_role(
        &core,
        &mut owner,
        (&pair.project, &pair.first),
        "worker",
        &["reboot"],
    )
    .await;
    client.leaves(&core);
    let (sign_in, reading, read_at): (String, String, i64) = core
        .db()
        .query_row(
            "SELECT a.sign_in, r.reading, r.read_at FROM accounts a
               JOIN account_readings r ON r.account_id = a.id WHERE a.id = ?1",
            [&pair.first.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let (asked, question) = mpsc::sync_channel(1);
    let (answer, release) = mpsc::channel();
    *client.held_answer.lock().unwrap() = Some(HeldAnswer {
        home: pair.first.home.clone(),
        asked,
        release,
    });
    let mut owner = restarts_after(&mut core, |db| {
        figures(db, &pair.first, reset, 3 * MINUTE);
    })
    .await;
    question.recv_timeout(BOUND).expect("the client was asked");

    // The client refuses the sign-in only after the old core has ended another running agent.
    // This recovery step is already waiting outside the project lock.
    let other = idle_role(
        &core,
        &mut owner,
        (&pair.project, &pair.second),
        "other",
        &[],
    )
    .await;
    let db = core.db();
    let terminal = other.terminal["id"].as_str().unwrap().to_owned();
    let released = tokio::spawn(async move {
        wait("the other agent to end with the core", move || {
            db.query_row(
                "SELECT 1 FROM generations
                 WHERE terminal_id = ?1 AND n = 1 AND end_reason = 'core_stop'",
                [&terminal],
                |_| Ok(()),
            )
            .ok()
        })
        .await;
        answer.send(()).expect("the client is still held");
    });

    let _owner = restarts_after(&mut core, |db| {
        let state: (String, u32, Option<String>, Option<i64>) = db
            .query_row(
                "SELECT state, attempts, reason, closed_at FROM recovery_episodes WHERE role_id = ?1",
                [role.id.as_str().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(state, ("waiting".into(), 0, None, None));
        let recorded: String = db
            .query_row(
                "SELECT json_extract(sign_in, '$.state') FROM accounts WHERE id = ?1",
                [&pair.first.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recorded, "signed_out", "the core received the late answer");

        // The person signs in again while the core is down.
        db.execute(
            "UPDATE accounts SET sign_in = ?2, updated_at = ?3 WHERE id = ?1",
            params![pair.first.id, sign_in, now()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
            params![pair.first.id, reading, read_at],
        )
        .unwrap();
    })
    .await;
    released.await.unwrap();
    let (_, returned) = comes_back(&core, &[role]).await;
    assert_eq!(returned.terminal["generation"], 2);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_retries_an_attempt_that_had_not_proved_its_session() {
    let (mut core, _vendor, mut owner, pair) =
        with_pair(looks_often("recovery_retry_ms = 10\n")).await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Undated);
    let mut role = idle_role(
        &core,
        &mut owner,
        (&pair.project, &pair.first),
        "worker",
        &["reboot"],
    )
    .await;
    pair.first.reading(&core, 20, reset);
    core.restart();
    let _owner = core.owner().await;
    let unproved = last_launch(&core);
    assert_eq!(unproved.session, role.launch.session);
    wait("the first attempt to wait for proof", || {
        (recovery::<String>(&core, &role, "state")? == "verifying").then_some(())
    })
    .await;
    client.leaves(&core);

    let _owner = restarts_after(&mut core, |db| figures(db, &pair.first, reset, 0)).await;
    role.terminal["generation"] = json!(2);
    let (_, returned) = comes_back(&core, &[role]).await;
    assert_eq!(returned.terminal["generation"], 3);
    assert_eq!(recovery::<u32>(&core, &returned, "attempts"), Some(2));
    let written_off: u32 = core
        .db()
        .query_row(
            "SELECT count(*) FROM recovery_history
             WHERE role_id = ?1 AND kind = 'proof' AND reason = 'core_restart'",
            [returned.id.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(written_off, 1, "startup counted the interrupted attempt");
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_window_without_a_time_makes_an_agent_wait_for_its_reset() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (100, reset), Told::Undated);
    let on = (pair.project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "worker", &["reboot"]).await;
    let change = |db: &Connection| old_figures(db, &pair.first, reset);
    let _owner = restarts_after(&mut core, change).await;
    waits_with(&core, &role, "limit").await;
    assert_eq!(recovery(&core, &role, "wait_due_at"), Some(reset));
    assert_no_launch(&core);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dated_stop_keeps_its_wait_when_restart_sees_room_asked_before_the_stop() {
    let reset = now() + 60 * MINUTE;
    let (mut core, client, mut owner, pair) = if has_a_probe() {
        let (mut core, _vendor, owner, pair) = fixture().await;
        let client = Stays::install(&mut core, (30, reset), Told::Undated);
        (core, client, owner, pair)
    } else {
        let mut core = looks_often("");
        fs::create_dir_all(core.service().platform.paths.home()).unwrap();
        // Registration introduces Claude here. Give those readers the release flag too.
        let client = Stays::install(&mut core, (30, reset), Told::Undated);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        (core, client, owner, pair)
    };
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reboot", "reset"], 0).await;
    let binding = adapter(&core, &role.terminal).unwrap();
    let since = parse_limit_timestamp(binding["binding"]["state_since"].as_str().unwrap()).unwrap();
    five_hour(&core, &pair.first, (100, reset), now());
    two_looks(&core).await;

    client.leaves(&core);
    let _owner = restarts_after(&mut core, |db| {
        let sample = now();
        let reading = json!({
            "source": "claude_usage_control", "read_at": timestamp(sample),
            "asked_at": since - 1, "verdict": "room",
            "windows": [{"name": "five_hour", "used_percent": 30, "resets_at": timestamp(reset),
                         "window_minutes": 300, "reached": false}],
        });
        assert_eq!(
            db.execute(
                "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
                params![pair.first.id, reading.to_string(), sample],
            )
            .unwrap(),
            1
        );
    })
    .await;
    waits_with(&core, &role, "limit").await;
    assert_eq!(recovery(&core, &role, "wait_due_at"), Some(reset));
    assert_no_launch(&core);

    five_hour(&core, &pair.first, (30, reset), now());
    let (_, resumed) = comes_back(&core, &[role]).await;
    assert_eq!(resumed.terminal["generation"], 2);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_passed_reset_needs_a_new_limits_answer_when_room_predates_the_stop() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    for used in [100, 30] {
        dated_recovery_after_reset(false, used).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_read_after_a_dated_reset_does_not_need_another_limits_answer() {
    if !has_a_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    dated_recovery_after_reset(true, 30).await;
}

async fn dated_recovery_after_reset(room_after_reset: bool, vendor_used: u64) {
    let (mut core, vendor, mut owner, pair) = extra_usage::with_extra_usage().await;
    // Leave fresh billing evidence so a quota read can only be required for recovery.
    extra_usage::extra_usage_for(&vendor, &mut owner, &pair.first, false).await;
    dated_charge_snapshot(&core, &pair.first, "after charge seed");
    let next_reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (100, next_reset), Told::Ago(0));
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let terminal = role.terminal["id"].as_str().unwrap();
    five_hour(&core, &pair.first, (100, next_reset), now());
    two_looks(&core).await;
    core.service().pty.test_type(terminal, b"exit\r");
    waits_with(&core, &role, "limit").await;
    assert_eq!(recovery(&core, &role, "wait_due_at"), Some(next_reset));
    client.leaves(&core);
    dated_charge_snapshot(&core, &pair.first, "after the first client left");
    print_stays_counts("first", &client);

    let trace_before_replacement = core.trace.0.lock().unwrap().len();
    let client = Stays::install(&mut core, (vendor_used, next_reset), Told::ExtraUsageOff);
    let service = core.service();
    // The old reader's in-memory proof would make Claude reuse the synthetic reading.
    // Age that proof without ageing the separately stored answer about extra charges.
    service.accounts.proofs.age(2 * MINUTE);
    let handle = store(&core);
    let account = handle
        .lock()
        .unwrap()
        .account(&pair.first.id)
        .unwrap()
        .unwrap();
    let needs_reading = service.extra_charges_need_reading(&account);
    if needs_reading {
        print_stays_counts("second before recovery", &client);
        print_dated_charge_trace(&core, &pair.first, "before recovery", &account);
    }
    assert!(
        !needs_reading,
        "the client must have a fresh answer about extra charges before recovery"
    );
    {
        let _locked = handle.lock().unwrap();
        let db = core.db();
        // Move the stop and its reset into the past without changing their order.
        // Only the time of the quota question differs between the two cases.
        let reset = now() - 1_000;
        let stop = reset - MINUTE;
        assert_eq!(
            db.execute(
                "UPDATE recovery_marks SET resets_at = ?2
                 WHERE terminal_id = ?1 AND generation = 1 AND at_limit = 1",
                params![terminal, reset],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            db.execute(
                "UPDATE generations SET launch = json_set(launch, '$.adapter.turn.end.at', ?2)
                 WHERE terminal_id = ?1 AND n = 1 AND ended_at IS NOT NULL",
                params![terminal, stop],
            )
            .unwrap(),
            1
        );
        let asked = if room_after_reset {
            reset + 1
        } else {
            stop - 1
        };
        // Both replies are fresh and name room in windows that still have time left.
        // The insert time is outside the fixture's one millisecond reader interval.
        pair.first.write_reading(&core, 30, next_reset, now());
        assert_eq!(
            db.execute(
                "UPDATE account_readings
                 SET reading = json_set(reading, '$.asked_at', ?2), read_at = read_at - 10
                 WHERE account_id = ?1",
                params![pair.first.id, asked],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            db.execute(
                "UPDATE recovery_episodes SET due_at = 0, wait_due_at = ?2
                 WHERE role_id = ?1 AND state = 'waiting'",
                params![role.id.as_str().unwrap(), reset],
            )
            .unwrap(),
            1
        );
    }

    if !room_after_reset && vendor_used == 100 {
        wait(
            "the new full answer to put recovery back at the limit",
            || {
                assert!(
                    core.launches.try_recv().is_err(),
                    "room asked before the stop must not start an agent at its limit"
                );
                (recovery::<String>(&core, &role, "wait_reason").as_deref() == Some("limit")
                    && recovery(&core, &role, "wait_due_at") == Some(next_reset))
                .then_some(())
            },
        )
        .await;
        assert_no_launch(&core);
    } else {
        let (_, resumed) = comes_back(&core, &[role]).await;
        assert_eq!(resumed.terminal["generation"], 2);
        assert_home(&resumed.launch, &pair.first);
        two_looks(&core).await;
        assert_no_launch(&core);
    }
    dated_charge_snapshot(&core, &pair.first, "after recovery");
    print_stays_counts("second after recovery", &client);
    let expected_caller = if room_after_reset {
        crate::accounts::recovery_payer::scoped().then_some("recovery_payer")
    } else {
        Some("recovery_quota")
    };
    assert_dated_callers(&core, &pair.first, trace_before_replacement, expected_caller);
    let asked = client.asked.load(Ordering::SeqCst);
    if room_after_reset {
        assert_eq!(
            asked,
            usize::from(crate::accounts::recovery_payer::scoped()),
            "room read after reset needs only the scoped recovery payer question, where required"
        );
    } else {
        assert_eq!(
            asked, 1,
            "pre-stop room needs one new recovery quota question"
        );
    }
    assert_eq!(client.received.load(Ordering::SeqCst), asked);
    client.leaves(&core);
}

fn assert_dated_callers(core: &Core, account: &Account, from: usize, caller: Option<&str>) {
    let questions: Vec<_> = core.trace.0.lock().unwrap()[from..]
        .iter()
        .filter_map(|event| match event.stage {
            Stage::Core(stage @ ("probe_launch_attempt" | "probe_frame_sent")) => {
                Some((stage, event.tag.clone()))
            }
            _ => None,
        })
        .collect();
    let matches = match (caller, questions.as_slice()) {
        (None, []) => true,
        (Some(caller), [("probe_launch_attempt", attempt), ("probe_frame_sent", frame)]) => {
            let prefix = format!("{}/", account.id);
            attempt == frame
                && attempt
                    .strip_prefix(&prefix)
                    .and_then(|tag| tag.split_once('/'))
                    .is_some_and(|(question, actual)| {
                        question.parse::<usize>().is_ok() && actual == caller
                    })
        }
        _ => false,
    };
    println!("dated recovery caller: expected {caller:?}, observed {questions:?}");
    assert!(matches, "dated recovery asked by an unexpected caller");
}

fn print_stays_counts(instance: &str, client: &Stays) {
    println!(
        "Stays {instance}: asked {}, received {}",
        client.asked.load(Ordering::SeqCst),
        client.received.load(Ordering::SeqCst),
    );
}

fn dated_charge_snapshot(core: &Core, account: &Account, phase: &str) {
    let row = store(core)
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    print_dated_charge_trace(core, account, phase, &row);
}

fn print_dated_charge_trace(
    core: &Core,
    account: &Account,
    phase: &str,
    row: &crate::store::AccountRecord,
) {
    let at = now();
    let observation = row.charges.evidence.program;
    let quota_age = row
        .account
        .limits
        .as_ref()
        .and_then(|limits| limits.age_ms(at));
    let prefix = format!("{}/", account.id);
    let trace = core.trace.0.lock().unwrap();
    let events: Vec<_> = trace
        .iter()
        .filter_map(|event| {
            let Stage::Core(mark) = event.stage else {
                return None;
            };
            let detail = if event.tag == account.id {
                ""
            } else {
                event.tag.strip_prefix(&prefix)?
            };
            Some((event.at.as_millis(), mark, detail.to_owned()))
        })
        .collect();
    drop(trace);
    println!(
        "{phase}: charges {observation:?}, age_ms {:?}, quota_age_ms {quota_age:?}, trace {events:?}",
        observation.map(|answer| at - answer.at),
    );
}

/// An agent in adehq's dialogue gets the line only once its session is proved, and the account is
/// looked at again for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_in_the_dialogue_that_goes_on_this_way_gets_its_line() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Undated);
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let launch = dialogue.launch();
    assert_home(&launch, &pair.first);
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(&mut owner, &role, "ade", &["reboot"], 0).await;
    let prompt = json!({"prompt": "Fix the build"});
    role.reports("UserPromptSubmit", prompt).await;
    wait("the turn", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;

    let change = |db: &Connection| old_figures(db, &pair.first, reset);
    let _owner = restarts_after(&mut core, change).await;
    let next = dialogue.launch();
    assert_resume(&next, &pair.first, &role.launch);
    role.terminal["generation"] = json!(2);
    let _peer = verified_claude(&core, &role.terminal, &next, true).await;
    decided(&core, &role, &["delivered"]).await;
    assert_eq!(dialogue.told(), 1);
    client.leaves(&core);
}

/// Events: the service gives new numbers, or it gives none and the client repeats its copy. After a
/// copy of a minute ago the client is held in the folder, after one of four minutes ago it leaves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_brings_every_agent_of_an_account_back() {
    if !has_a_probe() {
        return;
    }
    let events = [
        (10 * MINUTE, 0),
        (3 * MINUTE, MINUTE),
        (3 * MINUTE, 4 * MINUTE),
    ];
    for (stored_ago, told_ago) in events {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), Told::Ago(told_ago));
        let on = (pair.project.as_str(), &pair.first);
        let mut roles = Vec::new();
        for key in ["one", "two", "three"] {
            roles.push(idle_role(&core, &mut owner, on, key, &["reboot"]).await);
        }
        let change = |db: &Connection| figures(db, &pair.first, reset, stored_ago);
        let _owner = restarts_after(&mut core, change).await;
        let mut back = Vec::new();
        for _ in &roles {
            back.push(comes_back(&core, &roles).await.0);
        }
        back.sort_unstable();
        assert_eq!(back, [0, 1, 2], "numbers of {told_ago} ms ago");
        let asked = [&client.asked, &client.status].map(|count| count.load(Ordering::SeqCst));
        assert_eq!(asked, [1, 0], "numbers of {told_ago} ms ago");
        client.leaves(&core);
    }
}

/// Events: while adehq was down, the person has given the account a key of its own, another
/// provider, or a sign-in without a plan. The numbers of the plan still show room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_account_would_now_pay_does_not_come_back() {
    if !has_a_probe() {
        return;
    }
    let key = r#"{"apiKeyHelper": "fixture-helper"}"#;
    let provider = r#"{"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}}"#;
    let events = [
        (Some(key), Told::Ago(0), "billing_route"),
        (Some(provider), Told::Ago(0), "billing_route"),
        (None, Told::Nobody, "sign_in"),
    ];
    for (settings, told, reason) in events {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), told);
        let on = (pair.project.as_str(), &pair.first);
        let role = idle_role(&core, &mut owner, on, "worker", &["reboot"]).await;
        let _owner = restarts_after(&mut core, |db| {
            figures(db, &pair.first, reset, 3 * MINUTE);
            if let Some(settings) = settings {
                fs::write(pair.first.home.join("settings.json"), settings).unwrap();
            }
        })
        .await;
        let ended = wait("the end of the recovery", || {
            let ended =
                "SELECT reason FROM recovery_episodes WHERE role_id = ?1 AND state = 'failed'";
            let id = role.id.as_str();
            (core
                .db()
                .query_row(ended, [id], |row| row.get::<_, String>(0)))
            .ok()
        })
        .await;
        assert_eq!(ended, reason);
        assert_no_launch(&core);
        client.leaves(&core);
    }
}

/// Event: the client is slow, and meanwhile the person starts an agent on another account and stops
/// the one that adehq is bringing back. The question holds up neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_starts_and_stops_agents_while_the_client_is_asked() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    let on = (pair.project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "worker", &["reboot"]).await;
    client.silent.store(true, Ordering::SeqCst);
    let change = |db: &Connection| old_figures(db, &pair.first, reset);
    let mut owner = restarts_after(&mut core, change).await;
    wait("the question", || {
        (client.asked.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    let attempt = core
        .service()
        .pty
        .park_attempt_of(role.id.as_str().unwrap());

    // The core waits for the client for fifteen seconds.
    let person = tokio::time::timeout(BOUND, async {
        let (project, account) = (&pair.project, &pair.second.id);
        core.launch(&mut owner, project, account, "new", "worker")
            .await;
        let stop = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0});
        ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
    })
    .await;
    // Before anything can fail: the core cannot stop while its client is silent.
    client.silent.store(false, Ordering::SeqCst);
    let over = attempt.parks_within(BOUND);
    attempt.open();
    assert!(person.is_ok(), "the person waited for the client");
    assert!(over, "waiting for the end of the attempt");
    assert_no_launch(&core);
    let state = "SELECT state FROM recovery_episodes WHERE role_id = ?1";
    let state: String = core
        .db()
        .query_row(state, [role.id.as_str()], |row| row.get(0))
        .unwrap();
    assert_eq!(state, "cancelled");
    client.leaves(&core);
}

/// Event: the person moves an agent to another account whose client is slow, and meanwhile starts
/// one agent and stops the one that moves. The question holds up neither, and the stop wins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_starts_and_stops_agents_while_a_relaunch_asks() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    let project = core.project("without-a-plan");
    let on = (project.as_str(), &pair.first);
    let role = idle_role(&core, &mut owner, on, "worker", &[]).await;
    under_lock(&core, || old_figures(&core.db(), &pair.second, reset));
    client.silent.store(true, Ordering::SeqCst);
    let args = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0,
                      "session": "resume", "account_id": pair.second.id});
    let mut other = core.owner().await;
    let press =
        tokio::spawn(async move { other.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    wait("the question", || {
        (client.asked.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;

    let person = tokio::time::timeout(BOUND, async {
        core.launch(&mut owner, &project, &pair.first.id, "new", "worker")
            .await;
        let stop = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0});
        ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);
    })
    .await;
    // Before anything can fail: the core cannot stop while its client is silent.
    client.silent.store(false, Ordering::SeqCst);
    let response = press.await.unwrap();
    assert!(person.is_ok(), "the person waited for the client");
    assert_eq!(response["error"]["code"], "interrupted", "{response}");
    assert_no_launch(&core);
    client.leaves(&core);
}

/// Event: the process of one agent crashes while another one stands idle at its prompt on the same
/// account, and nobody has given new numbers for ten minutes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_crashed_beside_an_idle_one_goes_on_after_one_question() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    let on = (pair.project.as_str(), &pair.first);
    let _idle = idle_role(&core, &mut owner, on, "idle", &[]).await;
    let crashed = idle_role(&core, &mut owner, on, "crashed", &["crash"]).await;
    under_lock(&core, || old_figures(&core.db(), &pair.first, reset));
    let terminal = crashed.terminal["id"].as_str().unwrap();
    core.service().pty.test_type(terminal, b"exit\r");

    comes_back(&core, &[crashed]).await;
    assert_eq!(client.asked.load(Ordering::SeqCst), 1);
    client.leaves(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date() {
    let reset = now() + 60 * MINUTE;
    let (core, client, mut owner, pair) = if has_a_probe() {
        let (mut core, _vendor, owner, pair) = fixture().await;
        let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
        (core, client, owner, pair)
    } else {
        let mut core = looks_often("");
        fs::create_dir_all(core.service().platform.paths.home()).unwrap();
        // Registration introduces Claude here. Give those readers the release flag too.
        let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        (core, client, owner, pair)
    };
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["crash"], 0).await;
    five_hour(&core, &pair.first, (100, reset), now());
    two_looks(&core).await;
    let terminal = role.terminal["id"].as_str().unwrap().to_owned();
    let mark = |column: &str| -> Option<i64> {
        let query = format!(
            "SELECT {column} FROM recovery_marks WHERE terminal_id = ?1 AND generation = 1"
        );
        core.db()
            .query_row(&query, [&terminal], |row| row.get(0))
            .ok()
            .flatten()
    };
    assert_eq!(mark("resets_at"), Some(reset));
    assert_eq!(mark("at_limit"), Some(0));

    five_hour(&core, &pair.first, (30, reset), now());
    let prompt_id = "check-the-build";
    role.reports(
        "UserPromptSubmit",
        json!({"prompt": "Check the build", "prompt_id": prompt_id}),
    )
    .await;
    role.reports(
        "Stop",
        json!({"background_tasks": [], "prompt_id": prompt_id}),
    )
    .await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    assert_ne!(role.state(&core), "at_limit");
    core.service().pty.test_type(&terminal, b"exit\r");

    let (_, returned) = comes_back(&core, &[role]).await;
    assert_eq!(
        recovery::<String>(&core, &returned, "cause").as_deref(),
        Some("crash")
    );
    assert_eq!(mark("at_limit"), Some(0));
    client.leaves(&core);
}

/// Event: a lead sends an agent on, the client names a key, and nothing starts. Another agent of that
/// account crashes within the minute in which one answer serves all of them. An answer that named a
/// key serves nobody, and neither does none: the numbers of a moment ago start no one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_named_a_key_brings_no_agent_back_where_a_key_pays() {
    if !has_a_probe() {
        return;
    }
    for method in ["api_key", "silent"] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
        let on = (pair.project.as_str(), &pair.first);
        let (_, process) = core
            .launch(&mut owner, &pair.project, &pair.second.id, "pm", "pm")
            .await;
        let mut lead = core.capability(&process).await.0;
        let sent = idle_role(&core, &mut owner, on, "sent", &[]).await;
        let crashed = idle_role(&core, &mut owner, on, "crashed", &["crash"]).await;
        plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
        under_lock(&core, || {
            // The account was named for the first start. From here on the plan decides.
            let forget = "DELETE FROM role_accounts WHERE role_id = ?1";
            let forgotten = core.db().execute(forget, [sent.id.as_str()]);
            assert_eq!(forgotten.unwrap(), 1);
            figures(&core.db(), &pair.first, reset, 0);
        });
        *client.method.lock().unwrap() = "api_key";
        let args = json!({"role_id": sent.id, "expect_generation": 1, "grace_ms": 0,
            "session": "resume"});
        let answer = lead.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        println!("a key is named: {answer}");
        assert!(answer["error"].is_object(), "{answer}");
        assert_no_launch(&core);

        *client.method.lock().unwrap() = method;
        let terminal = crashed.terminal["id"].as_str().unwrap();
        core.service().pty.test_type(terminal, b"exit\r");
        if method == "silent" {
            waits_with(&core, &crashed, "sign_in_check").await;
        } else {
            let failed =
                "SELECT reason FROM recovery_episodes WHERE role_id = ?1 AND state = 'failed'";
            let reason = wait("the end of the recovery", || {
                let id = crashed.id.as_str();
                (core
                    .db()
                    .query_row(failed, [id], |row| row.get::<_, String>(0)))
                .ok()
            })
            .await;
            assert_eq!(reason, "billing_route");
        }
        assert_no_launch(&core);
        client.leaves(&core);
    }
}
