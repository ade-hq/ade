//! A model whose provider had no capacity (pick.md, "An overloaded model"): new sessions pass
//! over it for half an hour, a verified session goes on, and an agent with nowhere to go gets one
//! more try at the end.
use super::{
    holds::{Shared, store, write_hold},
    *,
};
use crate::{
    ipc::control::tests::stop_reasons::{Lead, millis},
    pick::after_choice,
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const BLOCK: i64 = 30 * MINUTE;
const SONNET: &str = "claude-sonnet-5-5";
const OPUS: &str = "claude-opus-5-5";
const TICKS: Duration = Duration::from_millis(600);
/// A failed try of the core that no gate check made.
const TRIED: &str = "account.managed_successor_unavailable";
const TOLD: [&str; 2] = [
    "notifications.gate_stop",
    "notifications.owner_move_blocked",
];

type Refusals<'a> = &'a [(&'a str, i64)];

/// A core that looks at its waits twelve times in `TICKS`.
fn core() -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\nrecovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

/// What the agent's first generation noted, in place of what it had.
fn write(db: &Connection, terminal: &Value, refusals: Refusals<'_>) {
    let noted: Vec<_> = (refusals.iter())
        .map(|(model, at)| json!({"model":model, "at":at}))
        .collect();
    let changed = db
        .execute(
            "UPDATE generations SET launch = json_set(launch, '$.adapter.overloads', json(?2))
             WHERE terminal_id = ?1 AND n = 1",
            params![terminal["id"].as_str(), json!(noted).to_string()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// The core reads and saves a generation under its own lock of the store.
fn note(core: &Core, terminal: &Value, refusals: Refusals<'_>) {
    let store = store(core);
    let _held = store.lock().unwrap();
    write(&core.db(), terminal, refusals);
}

/// The time that the agent's block names comes, and the refusals are these by then.
fn block_ends(core: &Core, terminal: &Value, until: i64, refusals: Refusals<'_>) {
    let store = store(core);
    let _held = store.lock().unwrap();
    let db = core.db();
    write(&db, terminal, refusals);
    let (id, skipped): (String, String) = db
        .query_row(
            "SELECT block_id, skipped FROM account_move_blocks
             WHERE terminal_id = ?1 AND cleared_at IS NULL",
            [terminal["id"].as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let mut skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
    for skip in &mut skipped {
        assert_eq!(skip["reason"], "model_overloaded");
        skip["until"] = json!(timestamp(until));
    }
    db.execute(
        "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1",
        params![id, json!(skipped).to_string()],
    )
    .unwrap();
}

/// The two models of the kind's table that the owner allows for Claude.
fn both(at: i64) -> [(&'static str, i64); 2] {
    [(SONNET, at), (OPUS, at + MINUTE)]
}

async fn started(core: &Core, owner: &mut Client, project: &str, key: &str) -> (Value, Launch) {
    let response = start(owner, project, key).await;
    (ok(&response).clone(), last_launch(core))
}

/// The session has another history on this account, so work can only go on there in a new one.
fn another_history(account: &Account, launch: &Launch) {
    let path = account.home.join("projects/team-fixture");
    fs::create_dir_all(&path).unwrap();
    let path = path.join(format!("{}.jsonl", launch.session));
    fs::write(path, b"another history\n").unwrap();
}

fn traced(core: &Core, stages: &[&'static str]) -> usize {
    let trace = core.trace.0.lock().unwrap();
    (trace.iter())
        .filter(|event| (stages.iter()).any(|&stage| event.stage == Stage::Core(stage)))
        .count()
}

async fn tab(owner: &mut Client, project: &str, terminal: &Value) -> Value {
    let listed = owner
        .req("terminal.list", json!({"project_id":project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]);
    tab.unwrap().clone()
}

/// An agent on the first account that is idle in a verified session, and an account that can
/// only take its work in a new session.
struct Agent {
    pair: Pair,
    started: Value,
    launch: Launch,
    _peer: Client,
}

impl Agent {
    async fn idle(core: &Core, owner: &mut Client) -> Self {
        pack_git(core, true);
        // The idle report starts a gate check of its own, and the cases check the gates.
        core.service().pty.test_queue_turn_gates();
        let pair = Pair::claude(core, owner, false).await;
        let (started, launch) = started(core, owner, &pair.project, "worker").await;
        assert_model(&launch, SONNET);
        let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
        another_history(&pair.second, &launch);
        idle(core, &mut peer, &started["terminal"], &launch).await;
        Self {
            pair,
            started,
            launch,
            _peer: peer,
        }
    }

    fn terminal(&self) -> &Value {
        &self.started["terminal"]
    }

    fn at_its_limit(&self, core: &Core) {
        self.pair.first.reading(core, 100, now() + HOUR);
        check_gates(core, &self.pair.project);
    }

    /// The agent stopped at its limit while both models had no capacity since `at`. The person
    /// has been told of the stop.
    async fn stopped(core: &Core, owner: &mut Client, at: i64) -> (Self, Value) {
        let agent = Self::idle(core, owner).await;
        note(core, agent.terminal(), &both(at));
        agent.at_its_limit(core);
        let tab = agent.waits_until(owner, Some(at + BLOCK)).await;
        wait("the message about the stop", || {
            (traced(core, &TOLD) == 1).then_some(())
        })
        .await;
        assert_ne!(tab["state"], "running", "{tab}");
        assert_no_launch(core);
        (agent, tab)
    }

    /// The tab once its block has the second account with this time of the next try.
    async fn waits_until(&self, owner: &mut Client, until: Option<i64>) -> Value {
        let mut skip = json!({"account_id":self.pair.second.id, "reason":"model_overloaded"});
        if let Some(until) = until {
            skip["until"] = json!(timestamp(until));
        }
        let bound = Instant::now() + BOUND;
        loop {
            let tab = tab(owner, &self.pair.project, self.terminal()).await;
            let skipped = tab["account_move_blocked"]["skipped"].as_array();
            if skipped.is_some_and(|skipped| skipped.contains(&skip))
                && tab["waits"]["reason"] == "move_blocked"
            {
                return tab;
            }
            assert!(Instant::now() < bound, "waiting for {skip}: {tab}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The core started the work once, in a new session on the second account.
    async fn goes_on(&self, core: &Core, model: &str) {
        let next = last_launch(core);
        assert_home(&next, &self.pair.second);
        assert_model(&next, model);
        assert_ne!(next.session, self.launch.session);
        let terminal = json!({"id":self.terminal()["id"], "generation":2});
        let _proof = verified_claude(core, &terminal, &next, false).await;
        wait("the new session", || finished_handover(core, &self.started)).await;
        tokio::time::sleep(TICKS).await;
        assert_no_launch(core);
        assert!(terminal_generation(core, self.terminal(), 2).is_some());
    }
}

/// Event: the computer starts again while the agent still waits for its model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_restarted_before_the_end_of_the_block_tries_once_when_it_ends() {
    let mut core = core();
    let mut owner = core.owner().await;
    let (agent, before) = Agent::stopped(&core, &mut owner, now() - 5 * MINUTE).await;
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    tokio::time::sleep(TICKS).await;
    let after = tab(&mut owner, &agent.pair.project, agent.terminal()).await;
    assert_eq!(
        after["account_move_blocked"],
        before["account_move_blocked"]
    );
    assert_no_launch(&core);

    block_ends(&core, agent.terminal(), now() - 1, &[]);
    agent.goes_on(&core, SONNET).await;
    let after = tab(&mut owner, &agent.pair.project, agent.terminal()).await;
    assert!(after["account_move_blocked"].is_null(), "{after}");
}

/// Event: the model is overloaded again when the first half hour is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_finds_no_account_keeps_the_block_and_tells_the_person_nothing_new() {
    let core = core();
    let mut owner = core.owner().await;
    let (agent, before) = Agent::stopped(&core, &mut owner, now() - 5 * MINUTE).await;
    assert_eq!(traced(&core, &[TRIED]), 0);

    let again = now() - MINUTE;
    block_ends(&core, agent.terminal(), now() - 1, &both(again));
    let after = agent.waits_until(&mut owner, Some(again + BLOCK)).await;
    tokio::time::sleep(TICKS).await;
    assert_eq!(traced(&core, &[TRIED]), 1);
    assert_eq!(after["waits"], before["waits"]);
    for same in ["block_id", "created_at", "evidence"] {
        let [before, after] = [&before, &after].map(|tab| &tab["account_move_blocked"][same]);
        assert_eq!(after, before, "{same}");
    }
    assert_eq!(traced(&core, &TOLD), 1);
    assert_no_launch(&core);

    // The second end gives a try of its own.
    block_ends(&core, agent.terminal(), now() - 1, &[]);
    agent.goes_on(&core, SONNET).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_try_follows_when_the_project_no_longer_moves_agents() {
    let core = core();
    let mut owner = core.owner().await;
    let (agent, _) = Agent::stopped(&core, &mut owner, now() - 5 * MINUTE).await;
    let accounts = [(&agent.pair.first, None), (&agent.pair.second, None)];
    plan(&core, &agent.pair.project, &accounts, &[], false);
    block_ends(&core, agent.terminal(), now() - 1, &[]);
    agent.waits_until(&mut owner, None).await;
    tokio::time::sleep(TICKS).await;
    assert_no_launch(&core);
}

/// Event: the clock was two hours ahead when the models were refused, and has been set right.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_that_was_set_back_does_not_make_the_agent_wait_longer() {
    let core = core();
    let mut owner = core.owner().await;
    let (agent, _) = Agent::stopped(&core, &mut owner, now() - 5 * MINUTE).await;
    let ahead = now() + 2 * HOUR;
    block_ends(&core, agent.terminal(), ahead + BLOCK, &both(ahead));
    agent.goes_on(&core, SONNET).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_carries_a_verified_session_to_the_same_overloaded_model() {
    let core = core();
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, launch) = started(&core, &mut owner, &pair.project, "worker").await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    note(&core, terminal, &both(now()));
    // Nothing that runs is touched.
    check_gates(&core, &pair.project);
    tokio::time::sleep(TICKS).await;
    assert!(terminal_generation(&core, terminal, 1).is_some());

    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &launch);
    assert_model(&next, SONNET);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_needs_a_new_session_takes_the_next_model() {
    // Refused before the choice, and between the choice and its admission.
    for after_the_choice in [false, true] {
        let core = core();
        let mut owner = core.owner().await;
        let agent = Agent::idle(&core, &mut owner).await;
        if after_the_choice {
            // The first choice still carries the session, and the second one starts a new one.
            let step = refuse(&core, agent.terminal());
            let project = agent.pair.project.clone();
            after_choice::set(&agent.pair.project, move |_| {
                after_choice::set(&project, step);
            });
        } else {
            note(&core, agent.terminal(), &[(SONNET, now())]);
        }
        agent.at_its_limit(&core);
        agent.goes_on(&core, OPUS).await;
    }
}

/// The step after a choice at which Sonnet turns out to be overloaded.
fn refuse(core: &Core, terminal: &Value) -> impl FnOnce(&str) + Send + use<> {
    let (store, db, terminal): (Shared, _, _) = (store(core), core.db(), terminal.clone());
    move |_| {
        let _held = store.lock().unwrap();
        write(&db, &terminal, &[(SONNET, now())]);
    }
}

/// Event: a lead starts one worker after another while the model is overloaded, and so does the
/// lead of another project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starts_in_every_project_take_the_next_model() {
    let core = core();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, launch) = started(&core, &mut owner, &pair.project, "first").await;
    assert_model(&launch, SONNET);
    let at = now() - MINUTE;
    note(&core, &first["terminal"], &[(SONNET, at)]);

    let projects = [
        ("same-account", &pair.first),
        ("other-account", &pair.second),
    ];
    let projects = projects.map(|(key, account)| {
        let project = core.project(key);
        plan(&core, &project, &[(account, None)], &[], false);
        project
    });
    for project in [&pair.project, &projects[0], &projects[1]] {
        let (_, launch) = started(&core, &mut owner, project, "second").await;
        assert_model(&launch, OPUS);
    }

    // The caller who names the model gets it.
    let named = json!({"project_id":pair.project, "role":{"key":"named","title":"named"},
        "client":"claude_code", "model":SONNET, "effort":"high", "cwd":{"kind":"project"},
        "control":{"set":"worker"}});
    ok(&owner.mutation("agent.start", named, Uuid::now_v7()).await);
    assert_model(&last_launch(&core), SONNET);

    // With both models refused the answer says why, and when the first of them ends.
    note(&core, &first["terminal"], &both(at));
    let refused = start(&mut owner, &pair.project, "third").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["retry_at"], timestamp(at + BLOCK), "{refused}");
    let candidates = details["candidates"].as_array().unwrap();
    for (model, at) in both(at) {
        for account in [&pair.first, &pair.second] {
            let row = (candidates.iter())
                .find(|row| row["account_id"] == account.id && row["model"] == model)
                .unwrap();
            assert_eq!(row["reasons"], json!(["capacity_block"]), "{row}");
            assert_eq!(row["until"], timestamp(at + BLOCK), "{row}");
        }
    }
    assert_no_launch(&core);

    // Neither one that is over nor one dated ahead counts.
    note(&core, &first["terminal"], &both(now() - BLOCK));
    let (_, launch) = started(&core, &mut owner, &pair.project, "fourth").await;
    assert_model(&launch, SONNET);
    note(&core, &first["terminal"], &both(now() + 10 * MINUTE));
    let (_, launch) = started(&core, &mut owner, &pair.project, "fifth").await;
    assert_model(&launch, SONNET);
}

/// Event: a person picks Claude Code while both of its models are overloaded and Codex has room
/// (pick.md, "A start on a chosen client").
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_client_whose_models_are_overloaded_is_refused_with_the_time() {
    let core = core();
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, _) = started(&core, &mut owner, &pair.project, "first").await;
    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    other.catalogue(&["gpt-6.2-sol"]);
    other.reading(&core, 20, now() + HOUR);
    let accounts = [(&other, None), (&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let at = now() - MINUTE;
    note(&core, &first["terminal"], &both(at));

    let mut args = json!({"project_id":pair.project, "role":{"key":"chosen","title":"chosen"},
        "client":"claude_code", "client_chosen":true, "cwd":{"kind":"project"},
        "control":{"set":"worker"}});
    let refused = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["client"], "claude_code", "{refused}");
    assert_eq!(details["retry_at"], timestamp(at + BLOCK), "{refused}");
    for row in details["candidates"].as_array().unwrap() {
        assert_eq!(row["client"], "claude_code", "{refused}");
    }
    assert_no_launch(&core);

    // Without the choice the plan has another client to start.
    args.as_object_mut().unwrap().remove("client_chosen");
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&response), &other);
    assert_model(&codex.recv_timeout(BOUND).unwrap(), "gpt-6.2-sol");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_chooses_again_before_its_admission_and_goes_on_after_it() {
    let core = core();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, _) = started(&core, &mut owner, &pair.project, "first").await;
    let terminal = first["terminal"].clone();
    after_choice::set(&pair.project, refuse(&core, &terminal));
    let (_, launch) = started(&core, &mut owner, &pair.project, "chosen").await;
    assert_model(&launch, OPUS);
    assert_home(&launch, &pair.first);

    note(&core, &terminal, &[]);
    let service = core.service();
    let launch_lock = service.before_launch(&pair.first.id);
    let project = pair.project.clone();
    let starting = {
        let launching = launch_lock.lock().unwrap();
        let starting = tokio::spawn(async move { start(&mut owner, &project, "admitted").await });
        wait_blocking("the admitted start", || {
            let count: i64 = core
                .db()
                .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
                .unwrap();
            count == 3
        });
        note(&core, &terminal, &[(SONNET, now())]);
        drop(launching);
        starting
    };
    ok(&starting.await.unwrap());
    assert_model(&last_launch(&core), SONNET);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_by_hand_goes_on_and_the_form_tells_of_the_model_it_names() {
    let core = core();
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, launch) = started(&core, &mut owner, &pair.project, "worker").await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    let at = now() - MINUTE;
    note(&core, terminal, &[(SONNET, at)]);

    let mut asked = json!({"project_id":pair.project, "role_id":started["role"]["id"],
        "session":"new"});
    let mut picker = directory_test_picker(&core).await;
    let by_table = picker.req("account.plan.preview", asked.clone()).await;
    assert_eq!(ok(&by_table)["next"]["model"], OPUS, "{by_table}");
    assert!(ok(&by_table)["reason"].is_null(), "{by_table}");
    asked["model"] = json!(SONNET);
    asked["effort"] = json!("high");
    let named = picker.req("account.plan.preview", asked).await;
    let named = ok(&named);
    assert_eq!(named["next"]["model"], SONNET, "{named}");
    assert_eq!(named["next"]["account_id"], pair.first.id, "{named}");
    assert_eq!(named["reason"], "capacity_block", "{named}");
    assert_eq!(named["retry_at"], timestamp(at + BLOCK), "{named}");

    let mut again = stop(&started);
    again["session"] = json!("resume");
    ok(&owner
        .mutation("agent.relaunch", again, Uuid::now_v7())
        .await);
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &launch);
    assert_model(&next, SONNET);
}

/// Event: the account that the agent prefers is free again while its model is overloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_waits_for_the_model_and_keeps_its_one_chance() {
    let core = core();
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, launch) = started(&core, &mut owner, &pair.project, "worker").await;
    let terminal = &first["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    let reset = now() + 5_000;
    pair.first.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    let away = last_launch(&core);
    assert_resume(&away, &pair.second, &launch);
    let current = json!({"id":terminal["id"], "generation":2});
    let mut peer = verified_claude(&core, &current, &away, true).await;
    wait("the move away", || {
        (move_states(&core, terminal) == ["done"]).then_some(())
    })
    .await;
    idle(&core, &mut peer, &current, &away).await;

    note(&core, terminal, &[(SONNET, now())]);
    reset_window(&core, &pair.first, reset).await;
    observe_clear(&core, &pair).await;
    tokio::time::sleep(TICKS).await;
    assert_no_launch(&core);
    assert!(pending_failback(&core, &first));

    note(&core, terminal, &[]);
    check_gates(&core, &pair.project);
    assert_resume(&last_launch(&core), &pair.first, &away);
    assert!(!pending_failback(&core, &first));
}

/// ADE-672, never for main.
#[derive(Clone, Copy, Default)]
struct Probe {
    old_wait: bool,
    not_held: bool,
    waits: bool,
}

async fn went_down(
    core: &mut Core,
    in_its_turn: bool,
    reset: Option<i64>,
) -> (Pair, Value, Launch) {
    went_down_in(core, in_its_turn, reset, Probe::default()).await
}

/// An agent whose computer went down in its turn, or right after it, and its model's refusals.
async fn went_down_in(
    core: &mut Core,
    in_its_turn: bool,
    reset: Option<i64>,
    probe: Probe,
) -> (Pair, Value, Launch) {
    let mut owner = core.owner().await;
    let pair = Pair::claude(core, &mut owner, false).await;
    let (started, launch) = started(core, &mut owner, &pair.project, "worker").await;
    let terminal = &started["terminal"];
    let id = |of: &Value| of["id"].as_str().unwrap().to_owned();
    if probe.not_held {
        let mut not_held = crate::pty::probe::NOT_HELD.lock().unwrap();
        not_held.insert(id(terminal));
    }
    if probe.waits {
        let mut waits = crate::pty::probe::WAITS.lock().unwrap();
        waits.insert(id(&started["role"]));
    }
    let mut peer = verified_claude(core, terminal, &launch, false).await;
    let mut events = vec![("UserPromptSubmit", json!({"prompt":"Fix the build"}))];
    if !in_its_turn {
        events.push(("Stop", json!({"background_tasks":[]})));
    }
    for (event, mut payload) in events {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(launch.session);
        hook(&mut peer, terminal, event, payload).await;
    }
    // The state cannot tell that a turn has ended: a session waits for input from its start on.
    let recorded = if in_its_turn {
        "last_prompt_submit"
    } else {
        "last_stop"
    };
    if probe.old_wait {
        wait("the turn's report", || {
            (adapter(core, terminal)?["binding"]["state"] == "waiting_input").then_some(())
        })
        .await;
    } else {
        wait("the turn's report", || {
            (!adapter(core, terminal)?[recorded].is_null()).then_some(())
        })
        .await;
    }
    reboot_policy(&mut owner, &started).await;
    if let Some(reset) = reset {
        pair.first.reading(core, 100, reset);
    }
    note(core, terminal, &both(now() - MINUTE));
    drop(peer);
    core.restart();
    (pair, started, launch)
}

/// The role's recovery once it waits for this reason. No attempt is spent on a wait.
async fn recovery_waits(core: &Core, project: &str, reason: &str) -> Value {
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let listed = owner.req("role.list", json!({"project_id":project})).await;
        let recovery = ok(&listed)["roles"][0]["recovery"].clone();
        if recovery["waiting"] == reason {
            assert_eq!(recovery["attempts"], 0, "{recovery}");
            return recovery;
        }
        assert!(Instant::now() < until, "waiting for {reason}: {recovery}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Change the one episode that waits.
fn episode(core: &Core, column: &str, at: i64) {
    let store = store(core);
    let _held = store.lock().unwrap();
    let changed = core
        .db()
        .execute(
            &format!("UPDATE recovery_episodes SET {column} = ?1 WHERE state = 'waiting'"),
            [at],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// Event: the computer starts again in the agent's turn while its model is overloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_waits_for_the_model_before_it_sends_its_line() {
    // On its own account; on the other one, since its own is used up; and there after a clock
    // that was ahead has been set back.
    for (reset, column, at) in [
        (None, "due_at", 0),
        (Some(HOUR), "due_at", 0),
        (Some(HOUR), "wait_due_at", 2 * HOUR),
    ] {
        let mut core = core();
        let reset = reset.map(|reset| now() + reset);
        let (pair, started, launch) = went_down(&mut core, true, reset).await;
        let before = recovery_waits(&core, &pair.project, "model_overloaded").await;
        tokio::time::sleep(TICKS).await;
        let after = recovery_waits(&core, &pair.project, "model_overloaded").await;
        assert_eq!(after["deadline_at"], before["deadline_at"]);
        assert_no_launch(&core);

        note(&core, &started["terminal"], &[]);
        episode(&core, column, now() + at);
        let next = last_launch(&core);
        let account = if reset.is_some() {
            &pair.second
        } else {
            &pair.first
        };
        assert_resume(&next, account, &launch);
        assert_model(&next, SONNET);
        assert_eq!(first_message(&next), Some(restart_line(&core).as_str()));
    }
}

/// Event: the model has capacity again after the attempt has looked and before its wait is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_is_free_by_the_end_of_an_attempt_is_tried_at_once() {
    let mut core = core();
    let (pair, started, launch) = went_down(&mut core, true, None).await;
    recovery_waits(&core, &pair.project, "model_overloaded").await;
    let end = now() + 2_000;
    note(&core, &started["terminal"], &both(end - BLOCK));
    let role = started["role"]["id"].as_str().unwrap();
    let attempt = core.service().pty.park_attempt_of(role);
    episode(&core, "due_at", now());
    let held = attempt.parks_within(BOUND);
    while now() <= end {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Before anything can fail: the core cannot stop while the attempt is held.
    attempt.open();
    assert!(held, "waiting for the attempt");
    assert_resume(&last_launch(&core), &pair.first, &launch);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_without_a_line_does_not_wait_for_the_model() {
    let mut core = core();
    let (pair, _, launch) = went_down(&mut core, false, None).await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &launch);
    assert_eq!(first_message(&next), None);
}

async fn without_a_line(probe: Probe) {
    let mut core = core();
    let (pair, _, launch) = went_down_in(&mut core, false, None, probe).await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &launch);
    assert_eq!(first_message(&next), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_red_the_old_wait_with_held_reports() {
    without_a_line(Probe {
        old_wait: true,
        ..Probe::default()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_red_a_recovery_that_waits_for_the_model() {
    without_a_line(Probe {
        waits: true,
        ..Probe::default()
    })
    .await;
}

/// The core as it is, in the job without the loopback alone: the other one has no time left.
#[cfg(not(feature = "test-loopback"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_green_a_hundred_times_in_a_row() {
    for run in 1..=100 {
        eprintln!("run {run}");
        without_a_line(Probe {
            not_held: true,
            ..Probe::default()
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_takes_the_earlier_of_its_limit_and_the_model() {
    let mut core = core();
    let reset = now() + 10 * MINUTE;
    let (pair, _, _) = went_down(&mut core, true, Some(reset)).await;
    let waiting = recovery_waits(&core, &pair.project, "limit").await;
    assert_eq!(waiting["next_check_at"], timestamp(reset), "{waiting}");
    assert_no_launch(&core);
}

/// Event: the agent's account is on hold for an hour, and the model it would go on with on the
/// other account has capacity again in ten minutes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_a_held_account_goes_on_elsewhere_when_the_model_is_free() {
    let mut core = core();
    let (pair, started, launch) = went_down(&mut core, true, None).await;
    recovery_waits(&core, &pair.project, "model_overloaded").await;
    let at = now() - 20 * MINUTE;
    note(&core, &started["terminal"], &both(at));
    write_hold(&store(&core), &pair.first.id, now() + HOUR);
    episode(&core, "due_at", now());
    // The lift of the hold still wakes the wait, so it keeps the hold's reason.
    let waiting = recovery_waits(&core, &pair.project, "account_held").await;
    assert_eq!(waiting["next_check_at"], timestamp(at + BLOCK), "{waiting}");
    assert_no_launch(&core);

    // Ten minutes later the hold still stands.
    note(&core, &started["terminal"], &both(at - 10 * MINUTE));
    episode(&core, "due_at", now());
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &launch);
    assert_model(&next, SONNET);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_waits_for_the_model_ends_at_its_deadline() {
    let mut core = core();
    let (pair, started, _) = went_down(&mut core, true, None).await;
    recovery_waits(&core, &pair.project, "model_overloaded").await;
    episode(&core, "deadline_at", now() - 1);
    episode(&core, "due_at", now() - 1);
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &pair.project, &started, "failed").await;
    assert_eq!(last["reason"], "deadline", "{last}");
    assert_no_launch(&core);
}

/// Event: the person takes the agent's account out of the plan while no model has capacity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_account_left_the_plan_gets_its_try_at_the_end_too() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    let at = now() - 5 * MINUTE;
    note(&core, agent.terminal(), &both(at));
    let project = &agent.pair.project;
    plan(&core, project, &[(&agent.pair.second, None)], &[], true);
    check_gates(&core, project);
    agent.waits_until(&mut owner, Some(at + BLOCK)).await;
    assert_no_launch(&core);

    block_ends(&core, agent.terminal(), now() - 1, &[]);
    agent.goes_on(&core, SONNET).await;
}

/// The lead need not start the agent again: the core does it when the model is free. Then the person
/// stops the project's moves, and nobody does it any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_gave_out_the_work_hears_that_the_core_tries_again_after_an_overload() {
    let core = core();
    pack_git(&core, true);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (lead, launch) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &pair.project, &lead, &launch).await;
    let (started, launch) = started(&core, &mut owner, &pair.project, "worker").await;
    let work = lead.gives(&started).await;
    let mut peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    another_history(&pair.second, &launch);
    idle(&core, &mut peer, &started["terminal"], &launch).await;
    let refused = now() - 5 * MINUTE;
    note(&core, &started["terminal"], &both(refused));
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    wait("the notice", || {
        (!work.told(&core).is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(TICKS).await;
    let ended = work.ended(&core);
    let at = millis(&ended["at"]);
    let until = refused + BLOCK;
    let mut record = json!({"reason": "no_account", "evidence": "adapter_state",
        "at": timestamp(at), "wait": ended["wait"], "until": timestamp(until), "goes_on": true});
    let what = "The provider's model is overloaded. adehq will try again by itself.";
    let notice = work.notice("worker", what, at, Some(until), at);
    work.told_once(&core, &record, &notice);

    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    for gone in ["until", "goes_on"] {
        record.as_object_mut().unwrap().remove(gone);
    }
    wait("the work without a promise", || {
        (work.ended(&core) == record).then_some(())
    })
    .await;
    block_ends(&core, &started["terminal"], now() - 1, &[]);
    record["wait_over"] = json!(true);
    wait("the end of the overload on the work", || {
        (work.ended(&core) == record).then_some(())
    })
    .await;
    assert_eq!(work.told(&core).len(), 1);
    assert_no_launch(&core);
}
