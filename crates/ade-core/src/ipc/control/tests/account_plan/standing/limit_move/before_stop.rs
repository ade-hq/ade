//! A change of client begins a new session, so everything that can refuse it is asked while the old
//! agent still stands (docs/contracts/accounts.md 5.3), and an agent with an open task keeps its
//! conversation (docs/contracts/pick.md, "Failback").
use super::super::super::keep_model::{CLAUDE, OPUS, SOL, policy, window_ends};
use super::*;
use crate::{pick::after_choice, pty::tests_hook::Gate};

mod unasked;

/// The fixture's Claude Code. Nobody is signed in on one account, or the client says nothing.
#[derive(Default)]
struct Asked {
    signed_out: Mutex<Option<PathBuf>>,
    silent: AtomicBool,
    asked: AtomicUsize,
}

impl Asked {
    fn install(core: &mut Core) -> Arc<Self> {
        let client = Arc::new(Self::default());
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let double = client.clone();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let home = home.map(PathBuf::from);
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        let status = json!({"authMethod": "claude.ai", "subscriptionType": "max",
                                            "configDirectory": home});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                    }
                    ["mcp", "serve"] => claude_answers::answer(&ctx),
                    ["--safe-mode", ..] => {
                        double.asked.fetch_add(1, Ordering::AcqRel);
                        while double.silent.load(Ordering::Acquire) {
                            if !matches!(ctx.sleep(Duration::from_millis(20)), Ok(None)) {
                                return;
                            }
                        }
                        if home.is_some() && *double.signed_out.lock().unwrap() == home {
                            claude_answers::nobody(&ctx);
                        } else {
                            claude_answers::answer(&ctx);
                        }
                    }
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
                        while let Ok(event) = ctx.next_event(true, BOUND) {
                            if matches!(event, Event::Eof | Event::Signal(_)) {
                                break;
                            }
                        }
                    }
                }
            }),
        );
        client
    }
}

/// How many handovers were begun, whatever became of them.
fn handovers(core: &Core) -> i64 {
    let count = "SELECT count(*) FROM role_handovers";
    core.db().query_row(count, [], |row| row.get(0)).unwrap()
}

/// Whether other work of the project can go on now.
fn project_is_free(core: &Core, project: &str) -> bool {
    let order = core.service().pty.project_role_operations(project);
    let until = Instant::now() + Duration::from_secs(2);
    while order.try_lock().is_err() {
        if Instant::now() > until {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

/// The check is held at this gate, the agent still runs, and the project is free. Otherwise the gate
/// opens before the case ends, since neither the core nor the case's own look can stop before.
#[track_caller]
fn beside(core: &Core, project: &str, terminal: &Value, gate: &Gate) {
    let generation = terminal["generation"].as_u64().unwrap();
    let held = gate.parks_within(BOUND);
    let runs = terminal_generation(core, terminal, generation).is_some();
    let free = project_is_free(core, project);
    if !(held && runs && free) {
        gate.open();
    }
    assert!(held, "nobody checked the new agent's start");
    assert!(runs, "the agent was stopped before the check");
    assert!(free, "the check holds the project's lock");
}

/// This account holds another history under the agent's id, so only a new session can begin there.
fn cannot_resume(account: &Account, launch: &Launch) {
    let sessions = account.home.join("projects/team-fixture");
    fs::create_dir_all(&sessions).unwrap();
    let other = sessions.join(format!("{}.jsonl", launch.session));
    fs::write(other, b"another history\n").unwrap();
}

/// The limit cut the agent's turn, and it rests. The account's own reading has room again: a full
/// one would be a gate, which stops the agent whether or not somebody can take over.
async fn rests_at_its_limit(core: &Core, pair: &Pair, role: &mut Role) {
    let reset = in_an_hour();
    let prompt = json!({"prompt": "Fix the build"});
    role.reports("UserPromptSubmit", prompt).await;
    let cut = json!({"error": "rate_limit"});
    role.reports("StopFailure", cut).await;
    shows_full(role, "another", reset).await;
    wait("the limit", || {
        let state = adapter(core, &role.terminal)?;
        (state["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    wait("the account's own reading of it", || {
        // The client's own answer can take its place within milliseconds, so the one before counts.
        let reading = stored(core, &pair.first);
        let before = reading["history"].as_array().into_iter().flatten();
        let mut windows = (before.chain([&reading]))
            .filter_map(|reading| reading["windows"].as_array())
            .flatten();
        windows
            .any(|window| window["used_percent"].as_f64() >= Some(100.0))
            .then_some(())
    })
    .await;
    under_lock(core, || pair.first.reading(core, 20, reset));
    idle(core, &mut role.peer, &role.terminal, &role.launch).await;
}

#[derive(Clone, Copy, PartialEq)]
enum Refusal {
    SignIn,
    Room,
    BillingRoute,
    Start,
}

/// The first account of the plan that could take the work refuses it during the check. The agent
/// is still there with its conversation, and that goes to the next account.
async fn refused(refusal: Refusal, reason: &str) {
    for next_has_room in [true, false] {
        let mut core = looks_often("");
        let client = Asked::install(&mut core);
        let codex = fake_codex(&core);
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (name, kind) = match refusal {
            Refusal::Start => ("codex", AccountClient::Codex),
            _ => ("third", AccountClient::ClaudeCode),
        };
        let other = Account::register(&core, &mut owner, name, kind, false).await;
        if kind == AccountClient::Codex {
            other.catalogue(&[SOL]);
        }
        other.reading(&core, 20, in_an_hour());
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        let accounts = [(&pair.first, None), (&other, None), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], true);
        let mut approved = vec![&pair.first, &pair.second];
        if kind == AccountClient::ClaudeCode {
            approved.push(&other);
        }
        approve_claude_copy(&core, &pair.project, &approved);
        if kind == AccountClient::ClaudeCode {
            cannot_resume(&other, &role.launch);
        }
        if !next_has_room {
            pair.second.reading(&core, 100, in_an_hour());
        }
        let gate = (core.service().pty).park_attempt_of(role.id.as_str().unwrap());
        rests_at_its_limit(&core, &pair, &mut role).await;
        beside(&core, &pair.project, &role.terminal, &gate);
        match refusal {
            Refusal::SignIn => {
                *client.signed_out.lock().unwrap() = Some(other.home.clone());
                core.service().accounts.proofs.age(2 * MINUTE);
                // Numbers of the last minute would prove the sign-in as well.
                let earlier = now() - 2 * MINUTE;
                under_lock(&core, || {
                    other.reading_at(&core, 20, in_an_hour(), earlier);
                });
            }
            Refusal::Room => under_lock(&core, || other.reading(&core, 100, in_an_hour())),
            Refusal::BillingRoute => {
                let settings = json!({"apiKeyHelper": "print-a-key"}).to_string();
                fs::write(other.home.join("settings.json"), settings).unwrap();
            }
            Refusal::Start => {
                let root = core.root.path();
                (core.machine).move_program(root.join("bin/codex"), root.join("elsewhere/codex"));
            }
        }
        gate.open();
        if next_has_room {
            assert_resume(&last_launch(&core), &pair.second, &role.launch);
        } else {
            let found = || Some(blocks(&core, &role).pop()?.0);
            let skipped = wait("the reasons", found).await;
            let left_out = json!([
                {"account_id": other.id, "reason": reason},
                {"account_id": pair.second.id, "reason": "reading_full"},
            ]);
            assert_eq!(skipped, left_out);
            assert_no_launch(&core);
        }
        assert_eq!(handovers(&core), 0, "a handover was begun");
        assert!(codex.try_recv().is_err());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_nobody_is_signed_in_to_does_not_cost_the_agent_its_session() {
    if require_probe() {
        refused(Refusal::SignIn, "signed_out").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_fills_up_meanwhile_does_not_cost_the_agent_its_session() {
    refused(Refusal::Room, "reading_full").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_somebody_else_pays_for_does_not_cost_the_agent_its_session() {
    refused(Refusal::BillingRoute, "billing_route_unknown").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_cannot_start_does_not_cost_the_agent_its_session() {
    refused(Refusal::Start, "unavailable").await;
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Meanwhile {
    Nothing,
    Key,
    Turn,
    Plan,
}

/// Two accounts beside the agent's own that could go on with its work, but only in a new session.
async fn two_others(core: &Core, owner: &mut Client, pair: &Pair, launch: &Launch) {
    let third = Account::register(core, owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(core, 20, in_an_hour());
    cannot_resume(&pair.second, launch);
    cannot_resume(&third, launch);
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    plan(core, &pair.project, &accounts, &[], true);
}

/// The agent and its tab are as they were when the check began, and no other account is asked for
/// it. Without such a change the work goes on in a new session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_a_turn_or_a_new_plan_during_the_check_leaves_the_agent_as_it_is() {
    use Meanwhile::*;
    for meanwhile in [Nothing, Key, Turn, Plan] {
        let core = looks_often("");
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        two_others(&core, &mut owner, &pair, &role.launch).await;
        let gate = (core.service().pty).park_attempt_of(role.id.as_str().unwrap());
        rests_at_its_limit(&core, &pair, &mut role).await;
        beside(&core, &pair.project, &role.terminal, &gate);
        let other = (meanwhile != Nothing)
            .then(|| (core.service().pty).park_attempt_of(role.id.as_str().unwrap()));
        match meanwhile {
            Nothing => {}
            Key => presses(&core, &role, b"x"),
            Turn => {
                let prompt = json!({"prompt": "Go on"});
                role.reports("UserPromptSubmit", prompt).await;
                wait("the turn", || {
                    (role.state(&core) == "running").then_some(())
                })
                .await;
            }
            Plan => plan(&core, &pair.project, &[(&pair.first, None)], &[], true),
        }
        gate.open();
        let Some(other) = other else {
            let next = last_launch(&core);
            assert_home(&next, &pair.second);
            assert_ne!(next.session, role.launch.session);
            assert_eq!(handovers(&core), 1);
            continue;
        };
        let asked = other.parks_within(LONG_ENOUGH);
        other.open();
        assert!(!asked, "{meanwhile:?}: another account is asked");
        let runs = terminal_generation(&core, &role.terminal, 1).is_some();
        assert!(runs, "{meanwhile:?}");
        assert_no_launch(&core);
        assert_eq!(handovers(&core), 0, "{meanwhile:?}");
        assert!(blocks(&core, &role).is_empty(), "{meanwhile:?}");
    }
}

/// Event: the agent's own account fills up during the check. That is a gate, which stops the agent
/// and looks for an account by itself. Two that look would each give the work to another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gate_that_stops_the_agent_during_the_check_gives_its_work_on_alone() {
    let core = looks_often("");
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    two_others(&core, &mut owner, &pair, &role.launch).await;
    let gate = (core.service().pty).park_attempt_of(role.id.as_str().unwrap());
    rests_at_its_limit(&core, &pair, &mut role).await;
    beside(&core, &pair.project, &role.terminal, &gate);

    // The gate has chosen, and is held before it begins anything.
    let (chose, chosen) = mpsc::channel();
    let (go_on, held) = mpsc::channel::<()>();
    after_choice::set(&pair.project, move |account| {
        chose.send(account.to_owned()).unwrap();
        let _ = held.recv_timeout(BOUND);
    });
    under_lock(&core, || pair.first.reading(&core, 100, in_an_hour()));
    check_gates(&core, &pair.project);
    let account = chosen.recv_timeout(BOUND);
    gate.open();
    assert_eq!(account.expect("the gate's choice"), pair.second.id);
    let early = core.launches.recv_timeout(LONG_ENOUGH);
    let begun = handovers(&core);
    go_on.send(()).unwrap();
    assert!(early.is_err(), "two looked for an account");
    assert_eq!(begun, 0, "two looked for an account");
    assert_home(&last_launch(&core), &pair.second);
    assert_eq!(handovers(&core), 1);
}

/// An agent that went on in Codex when its only Claude account was used up.
struct Away {
    project: String,
    first: Account,
    codex: Account,
    started: Value,
    launch: Launch,
    launches: mpsc::Receiver<Launch>,
}

impl Away {
    async fn start(core: &Core, owner: &mut Client, seat: &str) -> Self {
        // The end of a turn starts a gate check of its own, and the cases check the gates.
        core.service().pty.test_queue_turn_gates();
        let launches = fake_codex(core);
        pack_git(core, true);
        let Pair { project, first, .. } = Pair::claude(core, owner, false).await;
        let codex = Account::register(core, owner, "codex", AccountClient::Codex, false).await;
        codex.catalogue(&[SOL]);
        codex.reading(core, 20, in_an_hour());
        plan(core, &project, &[(&first, None), (&codex, None)], &[], true);
        let args = json!({"project_id": project, "role": {"key": "agent", "title": "agent"},
            "client": CLAUDE, "account_id": first.id, "model": OPUS, "effort": "high",
            "cwd": {"kind": "project"}, "control": {"set": seat}});
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        let before = last_launch(core);
        let mut peer = verified_claude(core, &started["terminal"], &before, false).await;
        idle(core, &mut peer, &started["terminal"], &before).await;
        under_lock(core, || first.reading(core, 100, in_an_hour()));
        check_gates(core, &project);
        let launch = launches.recv_timeout(BOUND);
        let away = Self {
            project,
            first,
            codex,
            started,
            launch: launch.expect("the agent goes on in Codex"),
            launches,
        };
        away.wrote_a_turn();
        prove_codex(core, &away.terminal(2), &away.launch, false).await;
        wait("the way there", || finished_handover(core, &away.started)).await;
        wait("the Codex session can be read", || {
            let state = adapter(core, &away.terminal(2))?;
            (state["binding"]["session"]["resumable"] == true).then_some(())
        })
        .await;
        away
    }

    fn terminal(&self, generation: u64) -> Value {
        json!({"id": self.started["terminal"]["id"], "generation": generation})
    }

    fn role(&self) -> &str {
        self.started["role"]["id"].as_str().unwrap()
    }

    /// Codex keeps one turn of the session, which a new agent can read.
    fn wrote_a_turn(&self) {
        write_codex_rollout(&self.codex, &self.launch);
        let name = format!("rollout-2026-12-18T00-00-00-{}.jsonl", self.launch.session);
        let path = self.codex.home.join("sessions/2026/12/18").join(name);
        let mut text = fs::read_to_string(&path).unwrap();
        for (role, kind, words) in [
            ("user", "input_text", "Fix the project build"),
            ("assistant", "output_text", "The build is fixed."),
        ] {
            let said = json!({"type": "message", "role": role,
                "content": [{"type": kind, "text": words}]});
            let row =
                json!({"type": "response_item", "timestamp": timestamp(now()), "payload": said});
            text.push_str(&format!("{row}\n"));
        }
        fs::write(path, text).unwrap();
    }

    async fn rests(&self, owner: &mut Client) {
        codex_notify(owner, &self.terminal(2), &self.launch.session).await;
    }

    fn first_has_room(&self, core: &Core) {
        under_lock(core, || window_ends(core, &self.first, &self.started, 1));
    }

    /// One look at the way back, to its end.
    fn weighed(&self, core: &Core) -> tokio::task::JoinHandle<()> {
        let service = core.service();
        let scope = GateScope::Project(self.project.clone());
        tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope))
    }

    /// The agent goes on where it is, and its way back is still open.
    #[track_caller]
    fn stays(&self, core: &Core) {
        assert!(terminal_generation(core, &self.terminal(2), 2).is_some());
        assert!(pending_failback(core, &self.started));
        assert_eq!(handovers(core), 1, "only the way there");
        assert_no_launch(core);
        assert!(self.launches.try_recv().is_err());
    }
}

/// The agent runs well in Codex. An answer that does not come from Claude Code costs it nothing,
/// and the project's other work does not wait for the client either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_way_back_to_a_silent_client_does_not_stop_the_agent_and_is_tried_again() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("vendor_command_timeout_ms = 3000\n");
    let client = Asked::install(&mut core);
    let mut owner = core.owner().await;
    let away = Away::start(&core, &mut owner, "worker").await;
    away.rests(&mut owner).await;
    core.service().accounts.proofs.age(2 * MINUTE);
    under_lock(&core, || {
        window_ends(&core, &away.first, &away.started, 1);
        // The numbers of a session there, which say nothing of the sign-in.
        let source = "UPDATE account_readings
                      SET reading = json_remove(json_set(reading, '$.source', 'claude_statusline'), '$.asked_at')
                      WHERE account_id = ?1";
        assert_eq!(core.db().execute(source, [&away.first.id]).unwrap(), 1);
    });
    let before = client.asked.load(Ordering::Acquire);
    client.silent.store(true, Ordering::Release);
    let look = away.weighed(&core);
    wait("the question to the first account", || {
        (client.asked.load(Ordering::Acquire) > before).then_some(())
    })
    .await;
    assert!(project_is_free(&core, &away.project));
    assert!(client.silent.load(Ordering::Acquire) && !look.is_finished());
    look.await.unwrap();
    away.stays(&core);
    assert_eq!(traced(&core, "account.return_refused"), 1);

    client.silent.store(false, Ordering::Release);
    let back = wait("the way back", || {
        check_gates(&core, &away.project);
        core.launches.try_recv().ok()
    })
    .await;
    assert_home(&back, &away.first);
    assert_ne!(back.session, away.launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_during_the_check_of_a_way_back_leaves_the_agent_and_the_way_open() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let away = Away::start(&core, &mut owner, "worker").await;
    away.rests(&mut owner).await;
    away.first_has_room(&core);
    let gate = core.service().pty.park_attempt_of(away.role());
    let look = away.weighed(&core);
    beside(&core, &away.project, &away.terminal(2), &gate);
    let id = away.started["terminal"]["id"].as_str().unwrap();
    core.service().pty.test_type(id, b"x");
    gate.open();
    look.await.unwrap();
    away.stays(&core);
}

/// A task as the core keeps it. A letter about it would begin a turn.
fn gives(core: &Core, project: &str, role: &str, purpose: &str) -> String {
    let (task, at) = (Uuid::now_v7().to_string(), now());
    under_lock(core, || {
        core.db()
            .execute(
                r#"INSERT INTO tasks (id, project_id, key, title, kind, state, last_step,
                                      created_by, created_at, opened_at, updated_at)
                   VALUES (?1, ?2, ?1, 'Count the rows', 'implementation', 'open', 'worker',
                           '{"kind":"core"}', ?3, ?3, ?3)"#,
                params![task, project, at],
            )
            .unwrap();
    });
    assigns(core, &task, role, purpose);
    task
}

fn assigns(core: &Core, task: &str, role: &str, purpose: &str) {
    under_lock(core, || {
        core.db()
            .execute(
                r#"INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor,
                                                 started_at)
                   VALUES (?1, ?2, ?3, ?4, 1, '{"kind":"core"}', ?5)"#,
                params![Uuid::now_v7().to_string(), task, role, purpose, now()],
            )
            .unwrap();
    });
}

/// Ends what is open of the task's assignments.
fn ends(core: &Core, task: &str, reason: &str) {
    under_lock(core, || {
        core.db()
            .execute(
                r#"UPDATE task_assignments
                   SET ended_at = ?2, "end" = json_object('reason', ?3, 'at', ?4)
                   WHERE task_id = ?1 AND ended_at IS NULL"#,
                params![task, now(), reason, timestamp(now())],
            )
            .unwrap();
    });
}

fn closes(core: &Core, task: &str) {
    ends(core, task, "closed");
    under_lock(core, || {
        let close = "UPDATE tasks SET state = 'closed', closed_at = ?2 WHERE id = ?1";
        assert_eq!(core.db().execute(close, params![task, now()]).unwrap(), 1);
    });
}

fn in_hand(core: &Core, role: &str) -> bool {
    let store = store(core);
    let store = store.lock().unwrap();
    store.task_in_hand(role).unwrap()
}

/// A review can send a task back to whoever handed it in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_is_in_an_agents_hands_until_it_is_closed_or_taken_from_it() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = worker(&core, &mut owner, &pair, "worker").await;
    let next = worker(&core, &mut owner, &pair, "next").await;
    let (role, next) = (role.id.as_str().unwrap(), next.id.as_str().unwrap());
    assert!(!in_hand(&core, role));
    for purpose in ["work", "review"] {
        for (end, held) in [
            (None, true),
            (Some("returned"), true),
            (Some("reviewed"), true),
            (Some("withdrawn"), false),
            (Some("taken_over"), false),
            (Some("start_failed"), false),
        ] {
            let task = gives(&core, &pair.project, role, purpose);
            if let Some(end) = end {
                ends(&core, &task, end);
            }
            assert_eq!(in_hand(&core, role), held, "{purpose}, {end:?}");
            closes(&core, &task);
            assert!(!in_hand(&core, role), "{purpose}, {end:?}, closed");
        }
    }
    for purpose in ["plan", "lead"] {
        let task = gives(&core, &pair.project, role, purpose);
        assert!(!in_hand(&core, role), "{purpose}");
        closes(&core, &task);
    }
    // Somebody else goes on with what the first one handed in.
    let task = gives(&core, &pair.project, role, "work");
    ends(&core, &task, "returned");
    let later = now();
    wait("a later start", || (now() > later).then_some(())).await;
    assigns(&core, &task, next, "work");
    assert!(!in_hand(&core, role));
    assert!(in_hand(&core, next));
}

/// Event: the Claude account of an agent has room again while its task waits for the review.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_goes_back_to_its_client_once_no_open_task_is_in_its_hands() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let away = Away::start(&core, &mut owner, "worker").await;
    away.rests(&mut owner).await;
    let work = gives(&core, &away.project, away.role(), "work");
    away.first_has_room(&core);
    away.weighed(&core).await.unwrap();
    away.stays(&core);
    ends(&core, &work, "returned");
    away.weighed(&core).await.unwrap();
    away.stays(&core);

    closes(&core, &work);
    away.weighed(&core).await.unwrap();
    let back = last_launch(&core);
    assert_home(&back, &away.first);
    assert_model(&back, OPUS);
    assert_ne!(back.session, away.launch.session);
}

/// Event: the same with a lead, whose task is open for days. It goes back once, from its rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_goes_back_once_from_its_rest_with_its_task_open() {
    let core = looks_often("");
    // The release offers a lead Claude Code alone.
    policy(&core, |policy| {
        let table = policy["kinds"]["standing"].as_array_mut().unwrap();
        table.push(json!({"client": "codex", "model": SOL, "tier": 4, "effort": "high"}));
    });
    let mut owner = core.owner().await;
    let away = Away::start(&core, &mut owner, "lead").await;
    gives(&core, &away.project, away.role(), "lead");
    away.first_has_room(&core);
    away.weighed(&core).await.unwrap();
    away.stays(&core);

    away.rests(&mut owner).await;
    away.weighed(&core).await.unwrap();
    let back = last_launch(&core);
    assert_home(&back, &away.first);
    let mut peer = verified_claude(&core, &away.terminal(3), &back, false).await;
    wait("the end of the way back", || {
        let done = "SELECT count(*) = 2 FROM role_handovers WHERE phase = 'done'";
        let done: bool = core.db().query_row(done, [], |row| row.get(0)).unwrap();
        done.then_some(())
    })
    .await;
    idle(&core, &mut peer, &away.terminal(3), &back).await;
    assert!(!pending_failback(&core, &away.started));
    away.weighed(&core).await.unwrap();
    assert!(terminal_generation(&core, &away.terminal(3), 3).is_some());
    assert_no_launch(&core);
    assert!(away.launches.try_recv().is_err());
}

/// Event: the limit of the agent's own account has just reset, and the lead gives it a task while
/// Claude Code is still asked. A way back begins a new session, so the agent stays with the task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_given_during_the_check_of_a_way_back_leaves_the_agent_and_the_way_open() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let away = Away::start(&core, &mut owner, "worker").await;
    away.rests(&mut owner).await;
    away.first_has_room(&core);
    let gate = core.service().pty.park_attempt_of(away.role());
    let look = away.weighed(&core);
    beside(&core, &away.project, &away.terminal(2), &gate);
    let work = gives(&core, &away.project, away.role(), "work");
    gate.open();
    look.await.unwrap();
    away.stays(&core);

    // The way back was not used up: it is taken once the task is closed.
    closes(&core, &work);
    let back = wait("the way back", || {
        check_gates(&core, &away.project);
        core.launches.try_recv().ok()
    })
    .await;
    assert_home(&back, &away.first);
}
