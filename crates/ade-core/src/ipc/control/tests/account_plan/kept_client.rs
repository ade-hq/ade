//! The client that a person chose for a role holds until they give it back to the plan. One that an
//! agent named holds for its start (pick.md, "The client a person chose"). The plan and the kind's
//! table prefer Codex in these cases.
use super::{
    keep_model::{CLAUDE, HOUR, SOL},
    picked_client::Mixed,
    *,
};

const RESET: i64 = 10 * 60 * 1000;

/// A core that looks at its waits often.
fn core() -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\nrecovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

/// The project's PM, connected as the agent that asks.
async fn pm(core: &Core, owner: &mut Client, mixed: &Mixed) -> Client {
    let (project, account) = (&mixed.claude.project, &mixed.claude.first.id);
    let (_, launch) = core.launch(owner, project, account, "pm", "pm").await;
    core.capability(&launch).await.0
}

/// A worker that somebody started on Claude Code, idle in a verified session.
struct Agent {
    mixed: Mixed,
    started: Value,
    launch: Launch,
    peer: Client,
}

impl Agent {
    async fn start(core: &Core, owner: &mut Client, by_person: bool) -> Self {
        pack_git(core, true);
        // The idle report starts a gate check of its own, and the cases check the gates themselves.
        core.service().pty.test_queue_turn_gates();
        let mixed = Mixed::new(core, owner).await;
        let args = mixed.start(json!({"client_chosen":true}));
        let response = if by_person {
            owner.mutation("agent.start", args, Uuid::now_v7()).await
        } else {
            let mut pm = pm(core, owner, &mixed).await;
            pm.mutation("agent.start", args, Uuid::now_v7()).await
        };
        let started = ok(&response).clone();
        assert_account(&started, &mixed.claude.first);
        let launch = last_launch(core);
        assert_home(&launch, &mixed.claude.first);
        let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
        idle(core, &mut peer, &started["terminal"], &launch).await;
        let agent = Self {
            mixed,
            started,
            launch,
            peer,
        };
        let chosen = agent.mixed.chosen(owner, &agent.started).await;
        let expected = if by_person {
            json!(CLAUDE)
        } else {
            Value::Null
        };
        assert_eq!(chosen, expected);
        agent
    }

    fn terminal(&self, generation: u64) -> Value {
        json!({"id":self.started["terminal"]["id"], "generation":generation})
    }

    /// Both Claude accounts are used up, and the gate stops the agent.
    fn at_its_limit(&self, core: &Core, until: i64) {
        self.mixed.use_up(core, until);
        check_gates(core, &self.mixed.claude.project);
    }

    /// The work goes on in Codex, in one new session.
    async fn goes_on_in_codex(&self, core: &Core) {
        let next = self.mixed.launches.recv_timeout(BOUND);
        let next = next.expect("the agent goes on in Codex");
        assert_model(&next, SOL);
        prove_codex(core, &self.terminal(2), &next, false).await;
        let handover = wait("the handover", || finished_handover(core, &self.started)).await;
        assert_eq!(handover.0, "other_client");
        assert_no_launch(core);
    }

    async fn relaunch(&self, caller: &mut Client, generation: u64, extra: Value) -> Value {
        let args = relaunch_args(&self.started, generation, extra);
        let response = caller.mutation("agent.relaunch", args, Uuid::now_v7());
        ok(&response.await).clone()
    }
}

fn relaunch_args(started: &Value, generation: u64, extra: Value) -> Value {
    let mut args = json!({"role_id":started["role"]["id"], "expect_generation":generation,
        "grace_ms":0, "session":"new"});
    for (name, value) in extra.as_object().unwrap() {
        args[name] = value.clone();
    }
    args
}

impl Mixed {
    fn use_up(&self, core: &Core, until: i64) {
        for account in [&self.claude.first, &self.claude.second] {
            account.reading(core, 100, until);
        }
    }

    async fn role(&self, owner: &mut Client, started: &Value) -> Value {
        let args = json!({"project_id":self.claude.project});
        let response = owner.req("role.list", args).await;
        let mut roles = ok(&response)["roles"].as_array().unwrap().iter();
        let role = roles.find(|role| role["id"] == started["role"]["id"]);
        role.unwrap().clone()
    }

    /// The client that the person chose for the role, or null.
    async fn chosen(&self, owner: &mut Client, started: &Value) -> Value {
        self.role(owner, started).await["control"]["chosen_client"].clone()
    }

    /// The agent waits for its own client until this time, and nothing was started elsewhere.
    async fn waits(&self, core: &Core, owner: &mut Client, started: &Value, until: i64) {
        let bound = Instant::now() + BOUND;
        loop {
            let role = self.role(owner, started).await;
            let recovery = &role["recovery"];
            if recovery["waiting"] == "limit" {
                assert_eq!(recovery["next_check_at"], timestamp(until), "{role}");
                assert_eq!(role["client"], CLAUDE, "{role}");
                assert_eq!(role["control"]["chosen_client"], CLAUDE, "{role}");
                break;
            }
            assert!(Instant::now() < bound, "waiting for the limit: {role}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.assert_nothing_started(core);
    }

    fn assert_nothing_started(&self, core: &Core) {
        assert_no_launch(core);
        assert!(self.launches.try_recv().is_err());
    }

    /// The agent's own account has room again, on a reading newer than what its wait looked at.
    async fn has_room_again(&self, core: &Core) {
        let looked = now();
        wait("a later reading", || (now() > looked).then_some(())).await;
        self.claude.first.reading(core, 20, now() + HOUR);
    }
}

async fn recovers_after_a_reset(owner: &mut Client, started: &Value) {
    let policy = json!({"role_id":started["role"]["id"], "on_reboot":false, "on_crash":false,
        "on_reset":true, "authority":"ade", "expect_revision":0});
    ok(&owner.req("role.recovery.set", policy).await);
}

/// Event: a person picked Claude Code for the agent. Its accounts are used up at night, and Codex
/// has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persons_client_waits_at_a_limit_and_goes_on_when_its_account_is_free() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::start(&core, &mut owner, true).await;
    recovers_after_a_reset(&mut owner, &agent.started).await;
    let until = now() + RESET;
    agent.at_its_limit(&core, until);
    let (mixed, started) = (&agent.mixed, &agent.started);
    mixed.waits(&core, &mut owner, started, until).await;

    mixed.has_room_again(&core).await;
    let next = last_launch(&core);
    assert_resume(&next, &mixed.claude.first, &agent.launch);
    let _proof = verified_claude(&core, &agent.terminal(2), &next, true).await;
    assert_eq!(mixed.chosen(&mut owner, started).await, CLAUDE);
    mixed.assert_nothing_started(&core);
}

/// Event: the same limit, and the project's PM had started the agent on Claude Code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_that_an_agent_named_holds_for_the_start_only() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let agent = Agent::start(&core, &mut owner, false).await;
    agent.at_its_limit(&core, now() + RESET);
    agent.goes_on_in_codex(&core).await;
}

/// Event: the person sees the agent stand at its limit and lets the plan choose its client again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_at_its_limit_goes_on_at_once_when_the_plan_has_its_client_again() {
    // Its recovery waits for the reset, or nothing does.
    for recovers in [true, false] {
        let core = core();
        let mut owner = core.owner().await;
        let agent = Agent::start(&core, &mut owner, true).await;
        let (mixed, started) = (&agent.mixed, &agent.started);
        if recovers {
            recovers_after_a_reset(&mut owner, started).await;
        }
        let until = now() + RESET;
        agent.at_its_limit(&core, until);
        if recovers {
            mixed.waits(&core, &mut owner, started, until).await;
        } else {
            wait("the stop at the limit", || {
                let runs = terminal_generation(&core, &started["terminal"], 1);
                runs.is_none().then_some(())
            })
            .await;
            mixed.assert_nothing_started(&core);
        }

        let args = json!({"role_id":started["role"]["id"], "client_chosen":false});
        let response = owner.req("role.set_profile", args).await;
        let role = &ok(&response)["role"];
        assert!(role["control"]["chosen_client"].is_null(), "{role}");
        agent.goes_on_in_codex(&core).await;
        assert!(mixed.chosen(&mut owner, started).await.is_null());
    }
}

/// Event: the person lets the plan choose the client again while the recovery is looking at the
/// waiting agent, and the look writes its next time after that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_while_the_recovery_looks_is_not_written_over() {
    // Codex has room, or is full too and has it again before Claude Code.
    for codex_full in [false, true] {
        let core = core();
        let mut owner = core.owner().await;
        let agent = Agent::start(&core, &mut owner, true).await;
        let (mixed, started) = (&agent.mixed, &agent.started);
        recovers_after_a_reset(&mut owner, started).await;
        let sooner = now() + RESET / 2;
        if codex_full {
            mixed.codex.reading(&core, 100, sooner);
        }
        let until = now() + RESET;
        agent.at_its_limit(&core, until);
        mixed.waits(&core, &mut owner, started, until).await;

        // A later reading of the full accounts brings a look, held once it has judged.
        let role = started["role"]["id"].as_str().unwrap();
        let gate = core.service().pty.park_attempt_of(role);
        let looked = now();
        wait("a later reading", || (now() > looked).then_some(())).await;
        mixed.use_up(&core, until);
        assert!(gate.parks_within(BOUND), "waiting for the recovery's look");
        let args = json!({"role_id":role, "client_chosen":false});
        ok(&owner.req("role.set_profile", args).await);
        gate.open();

        if codex_full {
            // One more look, by the plan, and then it waits for the reset that look found.
            let due = "SELECT due_at FROM recovery_episodes WHERE closed_at IS NULL";
            // Probe: what stands there at the end of the bound.
            let bound = Instant::now() + BOUND;
            loop {
                let at: Option<i64> = core.db().query_row(due, [], |row| row.get(0)).unwrap();
                if at == Some(sooner) || Instant::now() >= bound {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            eprintln!("W864 now {} sooner {sooner} until {until}", now());
            eprintln!(
                "W864 accounts first {} second {} codex {}",
                mixed.claude.first.id, mixed.claude.second.id, mixed.codex.id
            );
            {
                let db = core.db();
                let mut rows = db
                    .prepare("SELECT * FROM recovery_episodes WHERE closed_at IS NULL")
                    .unwrap();
                let names: Vec<String> = rows
                    .column_names()
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect();
                let mut found = rows.query([]).unwrap();
                while let Some(row) = found.next().unwrap() {
                    for (index, name) in names.iter().enumerate() {
                        let value: rusqlite::types::Value = row.get(index).unwrap();
                        eprintln!("W864 episode {name} = {value:?}");
                    }
                }
                let mut rows = db
                    .prepare("SELECT account_id, read_at, reading FROM account_readings")
                    .unwrap();
                let mut found = rows.query([]).unwrap();
                while let Some(row) = found.next().unwrap() {
                    let account: String = row.get(0).unwrap();
                    let read: i64 = row.get(1).unwrap();
                    let reading: String = row.get(2).unwrap();
                    eprintln!("W864 reading {account} read_at {read} {reading}");
                }
            }
            eprintln!("W864 role {}", mixed.role(&mut owner, started).await);
            let at: Option<i64> = core.db().query_row(due, [], |row| row.get(0)).unwrap();
            assert_eq!(at, Some(sooner), "W864 due_at at the end of the bound");
            mixed.assert_nothing_started(&core);
        } else {
            agent.goes_on_in_codex(&core).await;
        }
    }
}

/// Event: the computer restarts while the Claude accounts are used up. Later the person starts a new
/// session and names nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_and_a_new_session_keep_the_persons_client() {
    let mut core = core();
    let mut owner = core.owner().await;
    let agent = Agent::start(&core, &mut owner, true).await;
    let terminal = agent.terminal(2);
    reboot_policy(&mut owner, &agent.started).await;
    let until = now() + RESET;
    agent.mixed.use_up(&core, until);
    let Agent {
        mixed,
        started,
        launch,
        peer,
    } = agent;
    drop((peer, owner));
    core.restart();
    let mut owner = core.owner().await;
    mixed.waits(&core, &mut owner, &started, until).await;

    mixed.has_room_again(&core).await;
    let (project, first) = (&mixed.claude.project, &mixed.claude.first);
    let next = last_launch(&core);
    assert_resume(&next, first, &launch);
    let _proof = verified_claude(&core, &terminal, &next, true).await;
    wait_recovery(&mut owner, project, &started, "recovered").await;

    let mut picker = directory_test_picker(&core).await;
    let asked = json!({"project_id":project, "role_id":started["role"]["id"], "session":"new"});
    let shown = picker.req("account.plan.preview", asked).await;
    assert_eq!(ok(&shown)["next"]["account_id"], first.id, "{shown}");
    let args = relaunch_args(&started, 2, json!({}));
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_account(ok(&response), first);
    assert_home(&last_launch(&core), first);
    assert_eq!(mixed.chosen(&mut owner, &started).await, CLAUDE);
    mixed.assert_nothing_started(&core);
}

/// Event: the person stopped the agent for the night. In the morning they press Start in its tab,
/// and later they start a new session there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_agent_starts_again_on_the_persons_client() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let agent = Agent::start(&core, &mut owner, true).await;
    let (mixed, started) = (&agent.mixed, &agent.started);
    let first = &mixed.claude.first;

    let stopped = owner.mutation("agent.stop", stop(started), Uuid::now_v7());
    ok(&stopped.await);
    // What the button sends: the session, and the account that it showed.
    let press = json!({"session":"resume", "expect_account_id":first.id});
    let resumed = agent.relaunch(&mut owner, 1, press).await;
    assert_account(&resumed, first);
    let next = last_launch(&core);
    assert_resume(&next, first, &agent.launch);
    assert_eq!(mixed.chosen(&mut owner, started).await, CLAUDE);
    let _proof = verified_claude(&core, &agent.terminal(2), &next, true).await;

    let stopped = owner.mutation("agent.stop", stop(&resumed), Uuid::now_v7());
    ok(&stopped.await);
    let press = json!({"expect_account_id":first.id});
    let new = agent.relaunch(&mut owner, 2, press).await;
    assert_account(&new, first);
    assert_home(&last_launch(&core), first);
    assert_eq!(mixed.chosen(&mut owner, started).await, CLAUDE);
    mixed.assert_nothing_started(&core);
}

/// Event: the PM works with an agent that its person keeps on Claude Code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_request_leaves_the_persons_client() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let agent = Agent::start(&core, &mut owner, true).await;
    let (mixed, started) = (&agent.mixed, &agent.started);
    let first = &mixed.claude.first;
    let mut pm = pm(&core, &mut owner, mixed).await;

    let new = agent.relaunch(&mut pm, 1, json!({})).await;
    assert_account(&new, first);
    assert_home(&last_launch(&core), first);

    // Another client that it names holds for that session.
    let named = json!({"client":"codex"});
    let away = agent.relaunch(&mut pm, 2, named).await;
    assert_account(&away, &mixed.codex);
    assert_model(&mixed.launches.recv_timeout(BOUND).unwrap(), SOL);
    assert_eq!(mixed.chosen(&mut owner, started).await, CLAUDE);

    // A start that chooses nothing.
    let stopped = owner.mutation("agent.stop", stop(&away), Uuid::now_v7());
    ok(&stopped.await);
    let start = || mixed.start(json!({}));
    let back = pm.mutation("agent.start", start(), Uuid::now_v7()).await;
    assert_account(ok(&back), first);
    assert_home(&last_launch(&core), first);
    assert_eq!(mixed.chosen(&mut owner, started).await, CLAUDE);

    // The same start of the person gives the client back to the plan.
    let stopped = owner.mutation("agent.stop", stop(ok(&back)), Uuid::now_v7());
    ok(&stopped.await);
    let response = owner.mutation("agent.start", start(), Uuid::now_v7()).await;
    assert_account(ok(&response), &mixed.codex);
    assert_model(&mixed.launches.recv_timeout(BOUND).unwrap(), SOL);
    assert!(mixed.chosen(&mut owner, started).await.is_null());
}

/// Event: the person replaces the agent with one on Codex, with its work handed over or without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_by_the_person_on_another_client_is_their_choice() {
    for handover in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let agent = Agent::start(&core, &mut owner, true).await;
        let (mixed, started) = (&agent.mixed, &agent.started);
        let mut extra = json!({"client":"codex", "expect_account_id":mixed.codex.id});
        if handover {
            extra["handover"] = json!({"note":"skip", "confirm":false});
        }
        let args = relaunch_args(started, 1, extra);
        let pressed = tokio::spawn(async move {
            let response = owner.mutation("agent.relaunch", args, Uuid::now_v7());
            response.await
        });
        let next = mixed.launches.recv_timeout(BOUND).unwrap();
        assert_model(&next, SOL);
        if handover {
            prove_codex(&core, &agent.terminal(2), &next, false).await;
        }
        assert_account(ok(&pressed.await.unwrap()), &mixed.codex);
        let mut owner = core.owner().await;
        assert_eq!(mixed.chosen(&mut owner, started).await, "codex");
        assert_no_launch(&core);
    }
}

/// Event: the project's PM replaces a working agent on an account whose folder is gone (`ade role
/// relaunch` sends the same request). Only a person hands over with a pack, so this one goes
/// without, and it stops nobody either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_names_an_account_that_cannot_start_stops_nobody() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mut agent = Agent::start(&core, &mut owner, true).await;
    let mut pm = pm(&core, &mut owner, &agent.mixed).await;
    let codex = &agent.mixed.codex;
    fs::remove_dir_all(&codex.home).unwrap();

    let named = json!({"client":"codex", "account_id":codex.id});
    let args = relaunch_args(&agent.started, 1, named);
    let refused = pm
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let error = &refused["error"];
    assert_eq!(error["code"], "account_unusable", "{refused}");
    assert_eq!(error["details"]["reason"], "home_missing", "{refused}");
    assert_eq!(error["admitted"], false, "{refused}");
    let mut packed = args;
    packed["handover"] = json!({"note":"skip"});
    let denied = pm.mutation("agent.relaunch", packed, Uuid::now_v7()).await;
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    agent.mixed.assert_nothing_started(&core);

    // The same process takes the next message and works on in the same session.
    let terminal = agent.terminal(1);
    let id = terminal["id"].as_str().unwrap();
    core.service().pty.test_type(id, b"Fix the build");
    wait("the message reaches the client", || {
        core.service().pty.test_prompt_last_write(id)
    })
    .await;
    let prompt = json!({"hook_event_name":"UserPromptSubmit",
        "session_id":agent.launch.session, "prompt":"Fix the build"});
    hook(&mut agent.peer, &terminal, "UserPromptSubmit", prompt).await;
    let working = wait("the turn", || {
        adapter(&core, &terminal).filter(|adapter| adapter["binding"]["state"] == "running")
    })
    .await;
    let session = &working["binding"]["session"]["id"];
    assert_eq!(session, &json!(agent.launch.session), "{working}");
    assert!(terminal_generation(&core, &terminal, 1).is_some());
}

/// Event: the person hands a working agent over to Codex on the account that the project's plan
/// gives. Codex is only where its vendor's installer put it, which is not on PATH: the plan counts
/// it as installed (accounts.md 2.7), and a start does not find it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plans_pick_that_cannot_start_stops_nobody_and_can_be_pressed_again() {
    // On Windows a start takes the vendor's program too.
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let agent = Agent::start(&core, &mut owner, true).await;
    let codex = &agent.mixed.codex;
    let on_path = core.root.path().join("bin/codex");
    let home = core.service().platform.paths.home().to_owned();
    let vendors = home.join(".local/bin/codex");
    core.machine.move_program(&on_path, &vendors);
    let count = |table: &str| -> i64 {
        let count = format!("SELECT count(*) FROM {table}");
        core.db().query_row(&count, [], |row| row.get(0)).unwrap()
    };
    let picks = count("pick_history");

    let press = relaunch_args(
        &agent.started,
        1,
        json!({"client":"codex", "expect_account_id":codex.id,
            "handover":{"note":"skip", "confirm":true}}),
    );
    let refused = owner
        .mutation("agent.relaunch", press.clone(), Uuid::now_v7())
        .await;
    let error = &refused["error"];
    assert_eq!(error["code"], "client_not_installed", "{refused}");
    assert_eq!(error["admitted"], false, "{refused}");
    agent.mixed.assert_nothing_started(&core);
    let terminal = agent.terminal(1);
    assert!(terminal_generation(&core, &terminal, 1).is_some());
    let working = adapter(&core, &terminal).unwrap();
    let session = &working["binding"]["session"]["id"];
    assert_eq!(session, &json!(agent.launch.session), "{working}");
    assert_eq!(count("role_handovers"), 0);
    assert_eq!(count("pick_history"), picks);

    // Codex is back on PATH, and the same press goes through.
    core.machine.move_program(&vendors, &on_path);
    let response = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    let handover = &ok(&response)["handover"];
    assert_eq!(handover["phase"], "confirming", "{response}");
    assert_eq!(handover["to"]["account_id"], codex.id, "{response}");
}

/// Event: the project has no plan, and the person replaces the agent on the default Codex account.
/// Before ADE has planned the start, another window makes another account the default. The person
/// agreed to the first one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_default_account_that_changes_at_the_press_stops_nobody() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = AccountClient::ClaudeCode;
    let claude = Account::register(&core, &mut owner, "claude", claude, false).await;
    let first = Account::register(&core, &mut owner, "first", AccountClient::Codex, false).await;
    let second = Account::register(&core, &mut owner, "second", AccountClient::Codex, false).await;
    for account in [&first, &second] {
        account.reading(&core, 20, now() + HOUR);
    }
    let default = |account: &Account| json!({"account_id":account.id});
    ok(&owner.req("account.set_default", default(&first)).await);
    let (started, launch) = core
        .launch(&mut owner, &project, &claude.id, "worker", "worker")
        .await;
    let terminal = &started["terminal"];
    let _peer = verified_claude(&core, terminal, &launch, false).await;

    let press = relaunch_args(
        &started,
        1,
        json!({"client":"codex", "handover":{"note":"skip", "confirm":true}}),
    );
    let id = terminal["id"].as_str().unwrap();
    let gate = core.service().pty.park_restart_of(id);
    let mut other = core.owner().await;
    let change = async {
        let parks = gate.clone();
        let parked = tokio::task::spawn_blocking(move || parks.parks_within(BOUND)).await;
        let changed = other.req("account.set_default", default(&second)).await;
        gate.open();
        (parked.unwrap(), changed)
    };
    let pressed = owner.mutation("agent.relaunch", press.clone(), Uuid::now_v7());
    let (refused, (parked, changed)) = tokio::join!(pressed, change);
    assert!(parked, "waiting for the press: {refused}");
    ok(&changed);
    let error = &refused["error"];
    assert_eq!(error["code"], "conflict", "{refused}");
    assert_eq!(error["details"]["state"], "changed", "{refused}");
    assert_eq!(error["admitted"], false, "{refused}");
    assert!(codex.try_recv().is_err());
    assert!(terminal_generation(&core, terminal, 1).is_some());
    let working = adapter(&core, terminal).unwrap();
    let session = &working["binding"]["session"]["id"];
    assert_eq!(session, &json!(launch.session), "{working}");

    // The next press names the account that is the default by now.
    let response = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    let handover = &ok(&response)["handover"];
    assert_eq!(handover["phase"], "confirming", "{response}");
    assert_eq!(handover["to"]["account_id"], second.id, "{response}");
}
