//! Probe (ADE-750), never merged: how long a PM, a lead and two workers on one Claude Code account
//! take to come back after a restart of the core, and for how long the role lock is held. The times
//! are those of the core's trace.
use super::*;
use claude_answers::Limits;

const KEYS: [(&str, &str); 4] = [
    ("pm", "pm"),
    ("lead", "lead"),
    ("one", "worker"),
    ("two", "worker"),
];
/// The client repeats a copy of this age without a word to the service.
const REPEATS_MS: i64 = 60_000;
/// How long the client stays after its input was closed.
const LEAVES: Duration = Duration::from_secs(2);
/// The first status line of an agent at work, and the time between two.
const LINES: Duration = Duration::from_secs(5);

/// `name question_ms status_ms undated line copy_ms earlier twice until_s`, from the environment.
struct Case {
    name: String,
    question: Duration,
    status: Duration,
    undated: bool,
    line: bool,
    copy_ms: i64,
    earlier: bool,
    twice: bool,
    until: Duration,
}

impl Case {
    fn asked() -> Self {
        let text = std::env::var("PROBE750").expect("PROBE750 names the case");
        let words: Vec<&str> = text.split_whitespace().collect();
        let number = |at: usize| words[at].parse::<u64>().unwrap();
        Self {
            name: words[0].into(),
            question: Duration::from_millis(number(1)),
            status: Duration::from_millis(number(2)),
            undated: number(3) == 1,
            line: number(4) == 1,
            copy_ms: i64::try_from(number(5)).unwrap(),
            earlier: number(6) == 1,
            twice: number(7) == 1,
            until: Duration::from_secs(number(8)),
        }
    }
}

/// The client in the folder of the four roles. Until it is `on` it answers at once.
struct Slow {
    on: AtomicBool,
    ends: AtomicBool,
    question: Duration,
    status: Duration,
    undated: bool,
    reset: i64,
    folder: Mutex<PathBuf>,
    kept: Mutex<HashMap<PathBuf, Limits>>,
    seen: Mutex<Vec<(i64, &'static str)>>,
}

impl Slow {
    fn install(core: &mut Core, case: &Case) -> Arc<Self> {
        let slow = Arc::new(Self {
            on: AtomicBool::new(false),
            ends: AtomicBool::new(false),
            question: case.question,
            status: case.status,
            undated: case.undated,
            reset: now() / 1_000 * 1_000 + 60 * MINUTE,
            folder: Mutex::default(),
            kept: Mutex::default(),
            seen: Mutex::default(),
        });
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let client = slow.clone();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => client.status(&ctx),
                    ["--safe-mode", ..] => client.question(&ctx),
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
                        // The case can be over.
                        let _ = send.send(launch);
                        while let Ok(event) = ctx.next_event(true, BOUND) {
                            if matches!(event, Event::Eof | Event::Signal(_)) {
                                break;
                            }
                        }
                    }
                }
            }),
        );
        slow
    }

    fn folder(ctx: &ProcCtx) -> PathBuf {
        let folder = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
        folder.map(PathBuf::from).unwrap_or_default()
    }

    fn slow(&self, folder: &Path) -> bool {
        self.on.load(Ordering::SeqCst) && *self.folder.lock().unwrap() == folder
    }

    fn notes(&self, what: &'static str) {
        self.seen.lock().unwrap().push((now(), what));
    }

    fn pause(&self, ctx: &ProcCtx, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until && !self.ends.load(Ordering::SeqCst) {
            let left = until.saturating_duration_since(Instant::now());
            if ctx.sleep(left.min(Duration::from_millis(50))).is_err() {
                return;
            }
        }
    }

    fn status(&self, ctx: &ProcCtx) {
        let folder = Self::folder(ctx);
        if self.slow(&folder) {
            self.notes("status asked");
            self.pause(ctx, self.status);
            self.notes("status told");
        }
        let status = json!({"authMethod": "claude.ai", "subscriptionType": "pro",
                            "configDirectory": folder});
        let _ = ctx.write_out(status.to_string().as_bytes());
    }

    fn question(&self, ctx: &ProcCtx) {
        let Some(request) = claude_answers::request(ctx) else {
            return;
        };
        let folder = Self::folder(ctx);
        let slow = self.slow(&folder);
        let copy = self.kept.lock().unwrap().get(&folder).copied();
        let copy = copy.filter(|copy| slow && now() - copy.given < REPEATS_MS);
        if slow {
            self.notes(if copy.is_some() {
                "question asked, has a copy"
            } else {
                "question asked"
            });
            let quick = Duration::from_millis(100);
            self.pause(ctx, copy.map_or(self.question, |_| quick));
        }
        let limits = copy.unwrap_or(Limits {
            given: now(),
            five_hour: (20, self.reset),
            seven_day: None,
        });
        let (good, mut kept) = limits.told();
        if slow && self.undated {
            kept.as_object_mut().unwrap().remove("fetchedAtMs");
        }
        claude_answers::keep(ctx, kept);
        self.kept.lock().unwrap().insert(folder, limits);
        claude_answers::reply(ctx, &request, good);
        if !slow {
            return;
        }
        self.notes("question told");
        while !self.ends.load(Ordering::SeqCst) {
            match ctx.next_event(true, Duration::from_millis(50)) {
                Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
        self.pause(ctx, LEAVES);
        self.notes("client left");
    }

    /// The client's copy in the account's folder is this old.
    fn has_copy(&self, account: &Account, age_ms: i64) {
        let limits = Limits {
            given: now() - age_ms,
            five_hour: (20, self.reset),
            seven_day: None,
        };
        let file = account.home.join(".claude.json");
        let mut state: Value = fs::read(&file)
            .map_or_else(|_| json!({}), |text| serde_json::from_slice(&text).unwrap());
        state["cachedUsageUtilization"] = limits.told().1;
        fs::write(file, state.to_string()).unwrap();
        let mut kept = self.kept.lock().unwrap();
        kept.insert(account.home.clone(), limits);
    }
}

/// The status line of a session has replaced the numbers that the core had asked for.
fn numbers_of_a_status_line(core: &Core, account: &Account, reset: i64) {
    under_lock(core, || {
        account.reading_at(core, 20, reset, now() - 5_000);
        let source = "UPDATE account_readings
                      SET reading = json_set(reading, '$.source', 'claude_statusline')
                      WHERE account_id = ?1";
        assert_eq!(core.db().execute(source, [&account.id]).unwrap(), 1);
    });
}

/// The core takes the numbers of a line only after a new answer of the service to this session.
async fn status_line(core: &Core, account: &Account, role: &mut Up, reset: i64) {
    role.used += 1;
    let window = json!({"used_percentage": 20 + role.used % 5, "resets_at": reset / 1_000});
    let payload = json!({"session_id": role.session, "rate_limits": {"five_hour": window},
                         "cost": {"total_api_duration_ms": 1_000 * role.used}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": payload,
        "truncated": false, "payload_bytes": payload.to_string().len(),
    }});
    role.peer.send(&line).await;
    if role.used == 1 {
        wait("the numbers of a status line", || {
            (stored(core, account)["source"] == "claude_statusline").then_some(())
        })
        .await;
    }
}

/// A role that has come back.
struct Up {
    peer: Client,
    terminal: Value,
    session: String,
    used: u64,
    next: Instant,
}

/// The stop waits for a client that is held, longer than the harness allows for.
fn restart(core: &mut Core) {
    let began = Instant::now();
    let stopped = core.lifetime.stop(Duration::from_secs(45)).unwrap();
    assert_eq!(stopped, Stopped::Graceful);
    core.thread.take().unwrap().join().unwrap().unwrap();
    eprintln!(
        "PROBE750 the core stopped in {:.1} s",
        began.elapsed().as_secs_f64()
    );
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let next = core.machine.another_instance();
    let settings = core.program_files.as_deref();
    let (service, thread) = Core::serve(next, &bin, settings, false, None);
    core.service = service;
    core.thread = Some(thread);
}

/// The marks of the running core since it was ready, in seconds.
fn marks(core: &Core) -> Vec<(f64, &'static str)> {
    let trace = core.trace.0.lock().unwrap();
    let ready = trace
        .iter()
        .rposition(|event| event.stage == Stage::Core("core.ready"));
    let Some(ready) = ready else {
        return Vec::new();
    };
    let zero = trace[ready].at;
    trace[ready..]
        .iter()
        .filter_map(|event| match event.stage {
            Stage::Core(mark) if mark.starts_with("probe.") || mark.starts_with("recovery.") => {
                Some((event.at.saturating_sub(zero).as_secs_f64(), mark))
            }
            _ => None,
        })
        .collect()
}

/// A person starts one more role of the project, on another account. The answer can take minutes.
async fn fifth(core: &Core, pair: &Pair, round: usize) -> tokio::task::JoinHandle<String> {
    let mut person = core.owner().await;
    let key = format!("fifth{round}");
    let start = json!({"t": "req", "id": 1, "op": "agent.start", "op_id": Uuid::now_v7(), "args": {
        "project_id": pair.project, "role": {"key": key, "title": key}, "client": "claude_code",
        "account_id": pair.second.id, "cwd": {"kind": "project"}, "control": {"set": "worker"}}});
    person.send(&start).await;
    let sent = Instant::now();
    tokio::spawn(async move {
        loop {
            let len = person.stream.read_u32().await.unwrap();
            assert_eq!(person.stream.read_u8().await.unwrap(), 0);
            let mut body = vec![0; usize::try_from(len - 1).unwrap()];
            person.stream.read_exact(&mut body).await.unwrap();
            let answer: Value = serde_json::from_slice(&body).unwrap();
            if answer["id"] == 1 {
                let waited = sent.elapsed().as_secs_f64();
                return format!(
                    "{waited:.1} s, ok {}, {}",
                    answer["ok"], answer["error"]["code"]
                );
            }
        }
    })
}

/// From "core ready" until the four are up or the time is over.
async fn comes_back(
    core: &Core,
    case: &Case,
    slow: &Slow,
    pair: &Pair,
    roles: &[Role],
    round: usize,
) -> Vec<Up> {
    let mut owner = core.owner().await;
    let ready = now();
    slow.seen.lock().unwrap().clear();
    let mut reader = core.owner().await;
    if case.earlier {
        let read = json!({"t": "req", "id": 1, "op": "account.read_limits",
                          "args": {"account_id": pair.first.id}});
        reader.send(&read).await;
    }
    let until = Instant::now() + case.until;
    let mut person = None;
    let mut up: Vec<Up> = Vec::new();
    let mut order = Vec::new();
    while up.len() < roles.len() && Instant::now() < until {
        if person.is_none()
            && marks(core)
                .iter()
                .any(|(_, mark)| *mark == "probe.lock_taken")
        {
            person = Some(fifth(core, pair, round).await);
        }
        for role in &mut up {
            if case.line && Instant::now() >= role.next {
                status_line(core, &pair.first, role, slow.reset).await;
                role.next += LINES;
            }
        }
        let Ok(launch) = core.launches.try_recv() else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        };
        let known = roles
            .iter()
            .position(|role| role.launch.session == launch.session);
        let Some(known) = known else {
            continue;
        };
        order.push(KEYS[known].0);
        let generation = roles[known].terminal["generation"].as_u64().unwrap() + round as u64;
        let terminal = json!({"id": roles[known].terminal["id"], "generation": generation});
        let peer = verified_claude(core, &terminal, &launch, true).await;
        up.push(Up {
            peer,
            terminal,
            session: launch.session.clone(),
            used: 0,
            next: Instant::now() + LINES,
        });
    }
    // The last start is marked once its lock is free again.
    tokio::time::sleep(Duration::from_millis(1_500)).await;

    let label = format!("PROBE750 {} restart {round}", case.name);
    let marks = marks(core);
    let at = |wanted: &str| -> Vec<f64> {
        let marks = marks.iter().filter(|(_, mark)| *mark == wanted);
        marks.map(|(at, _)| *at).collect()
    };
    let starts: Vec<String> = at("recovery.started")
        .iter()
        .map(|at| format!("{at:.1}"))
        .collect();
    let (taken, freed) = (at("probe.lock_taken"), at("probe.lock_freed"));
    let spans: Vec<f64> = taken
        .iter()
        .zip(&freed)
        .map(|(from, to)| to - from)
        .collect();
    let longest = spans.iter().copied().fold(0.0, f64::max);
    eprintln!(
        "{label} RESULT {} of 4 up {order:?} at [{}] s; lock {} times, {:.1} s in all, longest {longest:.1} s",
        up.len(),
        starts.join(", "),
        spans.len(),
        spans.iter().sum::<f64>(),
    );
    let person = match person {
        Some(person) if person.is_finished() => person.await.unwrap(),
        Some(person) => {
            person.abort();
            "no answer yet".into()
        }
        None => "not asked".into(),
    };
    eprintln!("{label} the fifth start, asked for while the lock was first held: {person}");
    let marks: Vec<String> = marks
        .iter()
        .map(|(at, mark)| format!("{at:.2} {mark}"))
        .collect();
    eprintln!("{label} core: {}", marks.join(" | "));
    let seen: Vec<String> = slow
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(at, what)| format!("{:.2} {what}", (at - ready) as f64 / 1_000.0))
        .collect();
    eprintln!("{label} client: {}", seen.join(" | "));
    let second = |at: Option<i64>| {
        at.map_or("none".into(), |at| {
            format!("{:.1}", (at - ready) as f64 / 1_000.0)
        })
    };
    for (role, (key, _)) in roles.iter().zip(KEYS) {
        let db = core.db();
        let stands = db.query_row(
            "SELECT state, wait_reason, due_at, attempts, probe FROM recovery_episodes
             WHERE role_id = ?1 ORDER BY opened_at DESC LIMIT 1",
            [role.id.as_str()],
            |row| {
                let (state, why): (String, Option<String>) = (row.get(0)?, row.get(1)?);
                let (due, tries): (Option<i64>, i64) = (row.get(2)?, row.get(3)?);
                let looks: i64 = row.get(4)?;
                Ok(format!(
                    "{state}, waits for {why:?}, next look at {} s, {tries} starts, {looks} waits",
                    second(due)
                ))
            },
        );
        let mut rows = db
            .prepare(
                "SELECT at, kind, reason FROM recovery_history
                 WHERE role_id = ?1 AND at >= ?2 ORDER BY seq",
            )
            .unwrap();
        let history: Vec<String> = rows
            .query_map(params![role.id.as_str(), ready - 5_000], |row| {
                let (at, kind): (i64, String) = (row.get(0)?, row.get(1)?);
                let why: Option<String> = row.get(2)?;
                Ok(format!(
                    "{} {kind} {}",
                    second(Some(at)),
                    why.unwrap_or_default()
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        eprintln!("{label} {key}: {stands:?}; {}", history.join(" | "));
    }
    let listed = owner
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    for tab in ok(&listed)["terminals"].as_array().unwrap() {
        let role = roles
            .iter()
            .position(|role| role.terminal["id"] == tab["id"]);
        if let Some(role) = role {
            eprintln!("{label} tab {}: state {}", KEYS[role].0, tab["state"]);
        }
    }
    up
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement of ADE-750"]
async fn four_roles_after_a_restart() {
    let case = Case::asked();
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let slow = Slow::install(&mut core, &case);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let mut roles = Vec::new();
    for (key, set) in KEYS {
        let (started, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, key, set)
            .await;
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        let role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        allow(&mut owner, &role, "ade", &["reboot"], 0).await;
        roles.push(role);
    }
    *slow.folder.lock().unwrap() = pair.first.home.clone();
    numbers_of_a_status_line(&core, &pair.first, slow.reset);
    slow.has_copy(&pair.first, case.copy_ms);
    slow.on.store(true, Ordering::SeqCst);

    restart(&mut core);
    let began = Instant::now();
    let mut up = comes_back(&core, &case, &slow, &pair, &roles, 1).await;
    if case.twice {
        // adehq is restarted once more, half a minute after the first time.
        while began.elapsed() < Duration::from_secs(30) {
            for role in &mut up {
                if case.line && Instant::now() >= role.next {
                    status_line(&core, &pair.first, role, slow.reset).await;
                    role.next += LINES;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        eprintln!(
            "PROBE750 {} numbers from {}",
            case.name,
            stored(&core, &pair.first)["source"]
        );
        drop(up);
        restart(&mut core);
        comes_back(&core, &case, &slow, &pair, &roles, 2).await;
    }
    slow.ends.store(true, Ordering::SeqCst);
    assert!(
        core.service().accounts.folders.wait_idle(BOUND),
        "a client is left"
    );
}
