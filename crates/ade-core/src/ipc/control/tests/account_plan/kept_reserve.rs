//! An account that keeps the rest of its limit (accounts.md 5.3). An agent that the core stopped
//! while only such an account was left gets one try when the reserve ends, and until then its tab
//! says for which account it waits and until when.
use super::{
    choice::nearly_used,
    holds::store,
    keep_model::{HOUR, SOL},
    picked_client::Mixed,
    *,
};
use crate::{supervisor::duty::DATED_RECHECK_MS, wire::accounts::parse_limit_timestamp};

const MINUTE: i64 = 60_000;
const BLOCK: i64 = 30 * MINUTE;
const TRIED: &str = "account.managed_successor_unavailable";
const TOLD: [&str; 2] = [
    "notifications.gate_stop",
    "notifications.owner_move_blocked",
];

/// A core that looks at its waits twenty times a second.
fn core() -> Core {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\nrecovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    pack_git(&core, true);
    // The idle report starts a gate check of its own, and the cases check the gates.
    core.service().pty.test_queue_turn_gates();
    core
}

/// The core has gone over its waits again, whatever the case wrote before.
async fn looks(core: &Core) {
    let service = core.service();
    let seen = service.pty.limit_looks();
    wait("the next looks of the core", || {
        (service.pty.limit_looks() >= seen + 3).then_some(())
    })
    .await;
}

fn traced(core: &Core, stages: &[&'static str]) -> usize {
    let trace = core.trace.0.lock().unwrap();
    (trace.iter())
        .filter(|event| (stages.iter()).any(|&stage| event.stage == Stage::Core(stage)))
        .count()
}

/// The core has made exactly this many tries that found no account.
async fn failed_tries(core: &Core, tries: usize) {
    wait("the try that found no account", || {
        (traced(core, &[TRIED]) >= tries).then_some(())
    })
    .await;
    looks(core).await;
    assert_eq!(traced(core, &[TRIED]), tries);
}

async fn tab(owner: &mut Client, project: &str, terminal: &Value) -> Value {
    let listed = owner
        .req("terminal.list", json!({"project_id":project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]);
    tab.unwrap().clone()
}

/// The stopped agent's tab, once one of the accounts that its block names is like this.
async fn shows(
    owner: &mut Client,
    project: &str,
    terminal: &Value,
    wanted: impl Fn(&Value) -> bool,
) -> Value {
    let bound = Instant::now() + BOUND;
    loop {
        let tab = tab(owner, project, terminal).await;
        let skipped = tab["account_move_blocked"]["skipped"].as_array();
        if tab["state"] != "running"
            && tab["waits"]["reason"] == "move_blocked"
            && skipped.is_some_and(|skipped| skipped.iter().any(&wanted))
        {
            return tab;
        }
        assert!(Instant::now() < bound, "waiting for the account: {tab}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn slowed(account: &Account, until: i64) -> Value {
    json!({"account_id":account.id, "reason":"slowed", "until":timestamp(until)})
}

/// The accounts of the block that stands, as the core keeps them.
fn kept(core: &Core, terminal: &Value) -> Vec<Value> {
    let skipped: String = core
        .db()
        .query_row(
            "SELECT skipped FROM account_move_blocks
             WHERE terminal_id = ?1 AND cleared_at IS NULL",
            [terminal["id"].as_str()],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&skipped).unwrap()
}

/// Every end that the block has comes now, together with what `change` writes. The core reads both
/// under its own lock of the store.
fn ends(core: &Core, terminal: &Value, change: impl FnOnce()) {
    let store = store(core);
    let _held = store.lock().unwrap();
    change();
    let mut skipped = kept(core, terminal);
    for skip in &mut skipped {
        if skip["until"].is_string() {
            skip["until"] = json!(timestamp(now() - 1));
        }
    }
    let changed = core
        .db()
        .execute(
            "UPDATE account_move_blocks SET skipped = ?2
             WHERE terminal_id = ?1 AND cleared_at IS NULL",
            params![terminal["id"].as_str(), json!(skipped).to_string()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// An agent on the first account, idle in a verified session that the second one can carry on.
struct Agent {
    pair: Pair,
    started: Value,
    launch: Launch,
    _peer: Client,
}

impl Agent {
    async fn idle(core: &Core, owner: &mut Client) -> Self {
        let pair = Pair::claude(core, owner, false).await;
        let response = start(owner, &pair.project, "worker").await;
        let started = ok(&response).clone();
        // The person's ceiling stops the agent here: the full window alone would not.
        let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
        assert_eq!(core.db().execute(bound, [&pair.first.id]).unwrap(), 1);
        let launch = last_launch(core);
        assert_home(&launch, &pair.first);
        let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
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
        self.pair.first.reading(core, 100, now() + 3 * HOUR);
        check_gates(core, &self.pair.project);
    }

    /// The agent stopped at its limit, and the second account keeps its reserve until this time.
    /// The person has been told of the stop.
    async fn waits(&self, core: &Core, owner: &mut Client, until: i64) -> Value {
        nearly_used(core, &self.pair.second, 94, until);
        self.at_its_limit(core);
        let wanted = slowed(&self.pair.second, until);
        let tab = shows(owner, &self.pair.project, self.terminal(), |skip| {
            *skip == wanted
        })
        .await;
        self.told(core).await;
        assert_eq!(tab["account_move_blocked"]["evidence"]["signal"], "slowed");
        assert_no_launch(core);
        tab
    }

    async fn told(&self, core: &Core) {
        wait("the message about the stop", || {
            (traced(core, &TOLD) == 1).then_some(())
        })
        .await;
    }

    /// The tab after a try that began at `from` and found the second account closed for this
    /// reason. The next try comes fifteen minutes after this one.
    async fn tried(&self, owner: &mut Client, reason: &str, from: i64) -> Value {
        let next = |skip: &Value| {
            let until = skip["until"].as_str().and_then(parse_limit_timestamp);
            skip["account_id"] == self.pair.second.id
                && skip["reason"] == reason
                && until.is_some_and(|until| until >= from + DATED_RECHECK_MS)
        };
        let tab = shows(owner, &self.pair.project, self.terminal(), next).await;
        let skipped = tab["account_move_blocked"]["skipped"].as_array().unwrap();
        let until = skipped.iter().find(|skip| next(skip)).unwrap()["until"].as_str();
        let until = until.and_then(parse_limit_timestamp).unwrap();
        assert!(until <= now() + DATED_RECHECK_MS, "{tab}");
        tab
    }

    /// The core carried the session on in the second account, once, and has recorded the end of the
    /// move. That is a step of its own after the session is verified, and it takes the block away.
    async fn goes_on(&self, core: &Core) {
        let next = last_launch(core);
        assert_resume(&next, &self.pair.second, &self.launch);
        let terminal = json!({"id":self.terminal()["id"], "generation":2});
        let _proof = verified_claude(core, &terminal, &next, true).await;
        wait("the recorded end of the move", || {
            (move_states(core, self.terminal()) == ["done"]).then_some(())
        })
        .await;
        looks(core).await;
        assert_no_launch(core);
        assert!(terminal_generation(core, self.terminal(), 2).is_some());
    }

    fn plan(&self, core: &Core, accounts: &[&Account], moves: bool) {
        let accounts: Vec<_> = accounts.iter().map(|account| (*account, None)).collect();
        plan(core, &self.pair.project, &accounts, &[], moves);
        // As the core does after every saved plan.
        check_gates(core, &self.pair.project);
    }
}

/// Event: one subscription is used up at night while the other keeps its last tenth, and the
/// computer starts again before that one's window is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_agent_gets_one_try_when_the_reserve_ends() {
    for restarts in [false, true] {
        let mut core = core();
        let mut owner = core.owner().await;
        let agent = Agent::idle(&core, &mut owner).await;
        let before = agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
        if restarts {
            drop(owner);
            core.restart();
            owner = core.owner().await;
        }
        looks(&core).await;
        assert_no_launch(&core);
        let after = tab(&mut owner, &agent.pair.project, agent.terminal()).await;
        assert_eq!(
            after["account_move_blocked"],
            before["account_move_blocked"]
        );

        let mut events = terminal_events(&core).await;
        ends(&core, agent.terminal(), || {
            agent.pair.second.reading(&core, 20, now() + HOUR);
        });
        agent.goes_on(&core).await;
        let after = tab(&mut owner, &agent.pair.project, agent.terminal()).await;
        assert!(after["account_move_blocked"].is_null(), "{after}");
        windows_get_the_end(&mut events, &agent.started).await;
    }
}

async fn terminal_events(core: &Core) -> Client {
    let (mut events, _) = core.hello(core.owner_pid, None, FEATURES).await;
    ok(&events
        .req(
            "events.subscribe",
            json!({"topics":["accounts", "roles", "terminals"]}),
        )
        .await);
    events
}

/// Every open window gets the agent's tab with these accounts in its block.
async fn windows_get(events: &mut Client, terminal: &Value, skipped: &Value) {
    let told = async {
        loop {
            let event = events.read().await;
            let tab = &event["data"]["terminal"];
            if event["name"] == "terminal.updated"
                && tab["id"] == terminal["id"]
                && tab["account_move_blocked"]["skipped"] == *skipped
            {
                return;
            }
        }
    };
    let told = tokio::time::timeout(BOUND, told).await;
    assert!(told.is_ok(), "waiting for a tab with {skipped}");
}

/// Every open window hears that the move is done, and the next it hears of the agent is its tab
/// without the block. The core holds the tab from the record to its last notice of it, so a later
/// one, as after a report of the agent, does not count: nothing makes it come.
async fn windows_get_the_end(events: &mut Client, started: &Value) {
    let (terminal, role) = (&started["terminal"]["id"], &started["role"]["id"]);
    let next = async {
        let mut done = false;
        loop {
            let event = events.read().await;
            let data = &event["data"];
            if done && (data["terminal"]["id"] == *terminal || data["role"]["id"] == *role) {
                return event;
            }
            done |= event["name"] == "account.move.updated"
                && data["move"]["terminal_id"] == *terminal
                && data["move"]["state"] == "done";
        }
    };
    let next = tokio::time::timeout(BOUND, next).await;
    let next = next.expect("a notice of the agent after the end of its move");
    assert_eq!(next["name"], "terminal.updated", "{next}");
    let tab = &next["data"]["terminal"];
    assert!(tab["account_move_blocked"].is_null(), "{next}");
}

/// Event: the person switches the project's automatic moves off, or takes the other account out of
/// its plan, while the agent waits for that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_promised_or_tried_while_the_project_would_not_move_the_agent_there() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    let before = agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
    let (first, second) = (&agent.pair.first, &agent.pair.second);
    let promise = &before["account_move_blocked"]["skipped"];
    let none = json!([{"account_id":second.id, "reason":"slowed"}]);
    let mut events = terminal_events(&core).await;
    let without: [(&[&Account], bool); 2] = [(&[first, second], false), (&[first], true)];
    for (accounts, moves) in without {
        agent.plan(&core, accounts, moves);
        windows_get(&mut events, agent.terminal(), &none).await;
        let after = tab(&mut owner, &agent.pair.project, agent.terminal()).await;
        assert_eq!(after["waits"], before["waits"]);
        // The person thinks better of it before the reserve ends.
        agent.plan(&core, &[first, second], true);
        windows_get(&mut events, agent.terminal(), promise).await;
    }

    agent.plan(&core, &[first, second], false);
    ends(&core, agent.terminal(), || {
        second.reading(&core, 20, now() + HOUR);
    });
    wait("the end of the reserve", || {
        (json!(kept(&core, agent.terminal())) == none).then_some(())
    })
    .await;
    looks(&core).await;
    assert_no_launch(&core);
}

/// Event: other agents go on with small tasks on the account that keeps its reserve, and each of
/// them moves the end on by a few minutes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_keeps_moving_brings_a_try_every_quarter_of_an_hour() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    let second = &agent.pair.second;
    let before = agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
    for tries in 1..=3 {
        let from = now();
        ends(&core, agent.terminal(), || {
            nearly_used(&core, second, 94, from + 5 * MINUTE);
        });
        let after = agent.tried(&mut owner, "slowed", from).await;
        failed_tries(&core, tries).await;
        assert_eq!(after["waits"], before["waits"]);
        for same in ["block_id", "created_at", "evidence"] {
            let [before, after] = [&before, &after].map(|tab| &tab["account_move_blocked"][same]);
            assert_eq!(after, before, "{same}");
        }
    }
    // The person was told of the stop, and of none of these tries.
    assert_eq!(traced(&core, &TOLD), 1);

    // A later end stays what it is.
    let later = slowed(second, now() + HOUR);
    let until = parse_limit_timestamp(later["until"].as_str().unwrap()).unwrap();
    ends(&core, agent.terminal(), || {
        nearly_used(&core, second, 94, until);
    });
    shows(&mut owner, &agent.pair.project, agent.terminal(), |skip| {
        *skip == later
    })
    .await;
    assert_no_launch(&core);

    ends(&core, agent.terminal(), || {
        second.reading(&core, 20, now() + HOUR);
    });
    agent.goes_on(&core).await;
}

/// What the live session on this account said before its window was over. It says nothing new until
/// its next turn, and nobody answers here when the core asks beside it.
fn unread(core: &Core, account: &Account) {
    account.reading_at(core, 94, now() - 1, now() - 10 * MINUTE);
}

/// Event: the project's lead stands idle on the account that keeps its reserve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_still_unread_after_its_reserve_is_tried_again_a_quarter_of_an_hour_later() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    let (project, second) = (&agent.pair.project, &agent.pair.second);
    let _lead = core
        .launch(&mut owner, project, &second.id, "lead", "lead")
        .await;
    let before = agent.waits(&core, &mut owner, now() + 2 * HOUR).await;

    let from = now();
    ends(&core, agent.terminal(), || unread(&core, second));
    let after = agent.tried(&mut owner, "reading_unknown", from).await;
    failed_tries(&core, 1).await;
    assert_eq!(after["waits"], before["waits"]);
    assert_no_launch(&core);

    ends(&core, agent.terminal(), || {
        second.reading(&core, 20, now() + HOUR);
    });
    agent.goes_on(&core).await;
    assert_eq!(traced(&core, &[TRIED]), 1);
}

/// Event: the client reports no reset for the window, or the account has had no reading since its
/// last one ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_that_nobody_ever_knew_gives_no_try() {
    for read in [true, false] {
        let core = core();
        let mut owner = core.owner().await;
        let agent = Agent::idle(&core, &mut owner).await;
        let (project, second) = (&agent.pair.project, &agent.pair.second);
        let _lead = core
            .launch(&mut owner, project, &second.id, "lead", "lead")
            .await;
        if read {
            nearly_used(&core, second, 94, now() + HOUR);
            let changed = core.db().execute(
                "UPDATE account_readings
                 SET reading = json_set(reading, '$.windows[0].resets_at', NULL)
                 WHERE account_id = ?1",
                [&second.id],
            );
            assert_eq!(changed.unwrap(), 1);
        } else {
            unread(&core, second);
        }
        agent.at_its_limit(&core);
        agent.told(&core).await;
        looks(&core).await;
        let tab = tab(&mut owner, project, agent.terminal()).await;
        assert_ne!(tab["state"], "running", "{tab}");
        assert!(tab["account_move_blocked"].is_null(), "{tab}");
        assert_eq!(traced(&core, &[TRIED]), 0);
        assert_no_launch(&core);
    }
}

/// Event: a person picked Claude Code for the agent, and Codex has room or will have it first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_of_another_client_is_no_way_on_for_the_client_a_person_chose() {
    for claude_waits in [true, false] {
        let core = core();
        let mut owner = core.owner().await;
        let mixed = Mixed::new(&core, &mut owner).await;
        let args = mixed.start(json!({"client_chosen":true}));
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let terminal = &ok(&response)["terminal"];
        let launch = last_launch(&core);
        assert_home(&launch, &mixed.claude.first);
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        let (project, second) = (&mixed.claude.project, &mixed.claude.second);
        let until = now() + 2 * HOUR;
        if claude_waits {
            nearly_used(&core, second, 94, until);
        } else {
            second.reading(&core, 100, until);
            nearly_used(&core, &mixed.codex, 99, now() + HOUR);
        }
        // The person's ceiling stops the agent here: the full window alone would not.
        let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
        assert_eq!(
            core.db().execute(bound, [&mixed.claude.first.id]).unwrap(),
            1
        );
        mixed.claude.first.reading(&core, 100, now() + 3 * HOUR);
        check_gates(&core, project);
        wait("the message about the stop", || {
            (traced(&core, &TOLD) == 1).then_some(())
        })
        .await;
        looks(&core).await;
        assert_no_launch(&core);
        assert!(mixed.launches.try_recv().is_err());
        let tab = tab(&mut owner, project, terminal).await;
        let block = &tab["account_move_blocked"];
        if !claude_waits {
            assert!(block.is_null(), "{tab}");
            continue;
        }
        assert_eq!(block["skipped"], json!([slowed(second, until)]), "{tab}");

        ends(&core, terminal, || second.reading(&core, 20, now() + HOUR));
        assert_resume(&last_launch(&core), second, &launch);
        assert!(mixed.launches.try_recv().is_err());
    }
}

/// Event: the only Claude account is used up, and the Codex account keeps its reserve while its
/// model has no capacity either. The work can go on there in a new session alone, so both count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_whose_model_is_overloaded_too_is_tried_after_the_later_end() {
    for reserve in [10 * MINUTE, 2 * HOUR] {
        let core = core();
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let claude = Account::register(
            &core,
            &mut owner,
            "claude",
            AccountClient::ClaudeCode,
            false,
        )
        .await;
        let codex =
            Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
        codex.catalogue(&[SOL]);
        for account in [&claude, &codex] {
            account.reading(&core, 20, now() + HOUR);
        }
        // The table of the work has the Codex model first, so the plan gets that account later.
        plan(&core, &project, &[(&claude, None)], &[], true);
        let response = start(&mut owner, &project, "worker").await;
        let terminal = &ok(&response)["terminal"];
        let launch = last_launch(&core);
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;

        plan(
            &core,
            &project,
            &[(&claude, None), (&codex, None)],
            &[],
            true,
        );
        let other = start_codex(&mut owner, &project, &codex, "other").await;
        let _other = launches.recv_timeout(BOUND).unwrap();
        let refusals = |refusals: Value| {
            let changed = core.db().execute(
                "UPDATE generations SET launch = json_set(launch, '$.adapter.overloads', json(?2))
                 WHERE terminal_id = ?1",
                params![other["terminal"]["id"].as_str(), refusals.to_string()],
            );
            assert_eq!(changed.unwrap(), 1);
        };
        let at = now() - 5 * MINUTE;
        {
            let store = store(&core);
            let _held = store.lock().unwrap();
            refusals(json!([{"model":SOL, "at":at}]));
        }
        let reserve = now() + reserve;
        nearly_used(&core, &codex, 99, reserve);
        // The person's ceiling stops the agent here: the full window alone would not.
        let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
        assert_eq!(core.db().execute(bound, [&claude.id]).unwrap(), 1);
        claude.reading(&core, 100, now() + 3 * HOUR);
        check_gates(&core, &project);
        let later = slowed(&codex, reserve.max(at + BLOCK));
        shows(&mut owner, &project, terminal, |skip| *skip == later).await;
        looks(&core).await;
        assert!(launches.try_recv().is_err());

        ends(&core, terminal, || {
            refusals(json!([]));
            codex.reading(&core, 20, now() + HOUR);
        });
        let next = launches.recv_timeout(BOUND);
        assert_model(&next.expect("the agent goes on in Codex"), SOL);
        assert_no_launch(&core);
    }
}
