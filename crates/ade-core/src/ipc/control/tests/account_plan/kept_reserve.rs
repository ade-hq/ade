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
#[track_caller]
fn ends(core: &Core, terminal: &Value, change: impl FnOnce()) {
    under_lock(core, || {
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
    })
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
        approve_claude_copy(
            &core,
            &agent.pair.project,
            &[&agent.pair.first, &agent.pair.second],
        );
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
    approve_claude_copy(
        &core,
        &agent.pair.project,
        &[&agent.pair.first, &agent.pair.second],
    );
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
    approve_claude_copy(
        &core,
        &agent.pair.project,
        &[&agent.pair.first, &agent.pair.second],
    );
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
        approve_claude_copy(&core, project, &[&mixed.claude.first, second]);
        let until = now() + 2 * HOUR;
        if claude_waits {
            nearly_used(&core, second, 94, until);
        } else {
            second.reading(&core, 100, until);
            nearly_used(&core, &mixed.codex, 99, now() + HOUR);
        }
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

const UNKNOWN: &str = "notifications.limits_unknown";
const SILENT: &str = "notifications.sign_in_unanswered";

/// The core first found the accounts unread `since` minutes ago, and its next look at them was due
/// `due` minutes after that. `change` is written with it. Returns the time of that first look.
#[track_caller]
fn later(core: &Core, terminal: &Value, (since, due): (i64, i64), change: impl FnOnce()) -> i64 {
    under_lock(core, || {
        change();
        let first = now() - since * MINUTE;
        let mut skipped = kept(core, terminal);
        let mut unread = 0;
        for skip in &mut skipped {
            if skip["unread_since"].is_string() {
                assert!(skip["until"].is_string(), "the core still looks: {skip}");
                skip["unread_since"] = json!(timestamp(first));
                skip["until"] = json!(timestamp(first + due * MINUTE));
                unread += 1;
            }
        }
        assert!(unread > 0, "{skipped:?}");
        let changed = core
            .db()
            .execute(
                "UPDATE account_move_blocks SET skipped = ?2
                 WHERE terminal_id = ?1 AND cleared_at IS NULL",
                params![terminal["id"].as_str(), json!(skipped).to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        first
    })
}

/// What the standing block says of this account, once it is like this.
async fn says(
    core: &Core,
    terminal: &Value,
    account: &Account,
    what: &str,
    wanted: impl Fn(&Value) -> bool,
) -> Value {
    // The hour of a silent client takes twelve seconds here.
    let bound = Instant::now() + Duration::from_secs(60);
    loop {
        let skipped: Option<String> = core
            .db()
            .query_row(
                "SELECT skipped FROM account_move_blocks
                 WHERE terminal_id = ?1 AND cleared_at IS NULL",
                [terminal["id"].as_str()],
                |row| row.get(0),
            )
            .ok();
        let skipped: Vec<Value> =
            skipped.map_or_else(Vec::new, |skipped| serde_json::from_str(&skipped).unwrap());
        let one = (skipped.iter()).find(|skip| skip["account_id"] == account.id);
        if let Some(one) = one.filter(|skip| wanted(skip)) {
            return one.clone();
        }
        assert!(Instant::now() < bound, "waiting for {what}: {skipped:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The core looks no more, and the block still has the account.
fn given_up(skip: &Value) -> bool {
    skip["reason"] == "reading_unknown"
        && skip["until"].is_null()
        && skip["unread_since"].is_string()
}

impl Agent {
    /// The hour is over: the person has one notice of it, the tab names no time, and no other try
    /// is made.
    async fn stays_down(&self, core: &Core, owner: &mut Client) {
        wait("the notice of the end", || {
            (traced(core, &[UNKNOWN]) > 0).then_some(())
        })
        .await;
        let second = &self.pair.second.id;
        let tab = shows(owner, &self.pair.project, self.terminal(), |skip| {
            skip["account_id"] == *second && given_up(skip)
        })
        .await;
        assert_eq!(
            tab["account_move_blocked"]["evidence"]["detail"],
            "The limits of the account that could take this agent are unknown",
        );
        looks(core).await;
        let tries = traced(core, &[TRIED]);
        looks(core).await;
        assert_eq!(traced(core, &[TRIED]), tries);
        assert_eq!(traced(core, &[UNKNOWN]), 1);
        assert_eq!(traced(core, &[SILENT]), 0);
        assert_no_launch(core);
    }
}

/// Event: the reserve is over, and the service gives no numbers for the plan of that account, so
/// the core would look every quarter of an hour for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_unread_for_an_hour_after_its_reserve_ends_the_wait_with_one_notice() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
    paid_sign_in::on_a_plan_without_numbers(&core, &agent.pair.second, false);

    let mut from = now();
    ends(&core, agent.terminal(), || {});
    for (tries, minutes) in [(1, 15), (2, 30), (3, 45)] {
        agent.tried(&mut owner, "reading_unknown", from).await;
        failed_tries(&core, tries).await;
        assert_eq!(traced(&core, &[UNKNOWN]), 0, "after {tries}");
        from = now();
        later(&core, agent.terminal(), (minutes, minutes), || {});
    }
    agent.tried(&mut owner, "reading_unknown", from).await;
    later(&core, agent.terminal(), (60, 60), || {});
    agent.stays_down(&core, &mut owner).await;
}

/// The recovery waits for the agent's own reset.
async fn recovery_waits(core: &Core) {
    wait("the recovery's wait for the reset", || {
        let open = "SELECT count(*) FROM recovery_episodes
                    WHERE state = 'waiting' AND wait_due_at IS NOT NULL";
        let open: i64 = core.db().query_row(open, [], |row| row.get(0)).unwrap();
        (open == 1).then_some(())
    })
    .await;
}

/// The reset of the agent's own account has come, wherever the core keeps that time, and a reading
/// taken after it shows room there. The recovery sees both at once, or neither.
fn own_reset_comes(core: &Core, account: &Account) {
    let service = core.service();
    let _turn = recovery_rests(&service);
    let shared = store(core);
    let _held = shared.lock().unwrap();
    let db = core.db();
    let was: String = db
        .query_row(
            "SELECT json_extract(reading, '$.windows[0].resets_at') FROM account_readings
             WHERE account_id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap();
    // A reading counts for the reset when it is taken after it.
    let (from, at) = (parse_limit_timestamp(&was).unwrap(), now() - 1_000);
    assert!(from > at + HOUR, "the reset is still ahead: {was}");
    for change in [
        "UPDATE recovery_episodes SET wait_due_at = ?2 WHERE wait_due_at = ?1",
        "UPDATE recovery_marks SET resets_at = ?2 WHERE resets_at = ?1",
    ] {
        db.execute(change, [from, at]).unwrap();
    }
    let launched = "UPDATE generations SET launch = replace(launch, ?1, ?2)";
    db.execute(launched, [&was, &timestamp(at)]).unwrap();
    account.write_reading(core, 20, now() + 5 * HOUR, now());
    let due = "UPDATE recovery_episodes SET due_at = 0 WHERE state = 'waiting'";
    db.execute(due, []).unwrap();
}

/// No recovery looks at anything while this is held.
fn recovery_rests(service: &crate::supervisor::Service) -> std::sync::MutexGuard<'_, ()> {
    let mut turn = None;
    wait_blocking("the recovery writer", || {
        turn = service.recovery.try_writer();
        turn.is_some()
    });
    turn.unwrap()
}

/// The end of the kept reserve comes while the recovery waits for the agent's own reset. Whether
/// the core tries another account then.
fn ends_beside_the_recovery(core: &Core, agent: &Agent) -> bool {
    let service = core.service();
    // Its own look would take the time away before the core sees it.
    let _turn = recovery_rests(&service);
    let (terminal, second) = (agent.terminal(), &agent.pair.second);
    let is_to_come = || {
        let skipped = kept(core, terminal);
        (skipped.iter()).any(|skip| skip["account_id"] == second.id && skip["until"].is_string())
    };
    assert!(is_to_come(), "no end is to come");
    paid_sign_in::on_a_plan_without_numbers(core, second, false);
    let gate = service.pty.park_try_of(terminal["id"].as_str().unwrap());
    ends(core, terminal, || {});
    // The time goes as the core looks, and a try begins right after it.
    wait_blocking("the look at the end", || !is_to_come());
    let tried = gate.parks_within(Duration::from_secs(2));
    gate.open();
    tried
}

/// Event: the limit of the agent's own account resets after that hour. Only a recovery that is on
/// for resets starts the agent then, and such an agent has no hour and no notice of its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn at_its_own_reset_an_agent_starts_only_with_a_recovery_and_then_has_no_hour() {
    for on_reset in [None, Some(false), Some(true)] {
        println!("the recovery after a reset: {on_reset:?}");
        let core = core();
        let mut owner = core.owner().await;
        let agent = Agent::idle(&core, &mut owner).await;
        let (first, second) = (&agent.pair.first, &agent.pair.second);
        if let Some(on_reset) = on_reset {
            let policy = json!({"role_id":agent.started["role"]["id"], "on_reboot":false,
                "on_crash":true, "on_reset":on_reset, "authority":"ade", "expect_revision":0});
            ok(&owner.req("role.recovery.set", policy).await);
        }
        agent.waits(&core, &mut owner, now() + 2 * HOUR).await;

        if on_reset == Some(true) {
            recovery_waits(&core).await;
            let tried = ends_beside_the_recovery(&core, &agent);
            assert!(!tried, "a try beside a recovery that is open");
            looks(&core).await;
            looks(&core).await;
            let left = kept(&core, agent.terminal());
            let hour = left.iter().any(|skip| skip["unread_since"].is_string());
            assert!(!hour, "an hour beside a recovery that is open: {left:?}");
            assert!(left.iter().all(|skip| skip["until"].is_null()), "{left:?}");
            assert_eq!(traced(&core, &[TRIED, UNKNOWN]), 0);
            assert_no_launch(&core);

            own_reset_comes(&core, first);
            assert_resume(&last_launch(&core), first, &agent.launch);
            assert_eq!(traced(&core, &[UNKNOWN]), 0);
            continue;
        }
        paid_sign_in::on_a_plan_without_numbers(&core, second, false);
        let from = now();
        ends(&core, agent.terminal(), || {});
        agent.tried(&mut owner, "reading_unknown", from).await;
        later(&core, agent.terminal(), (60, 60), || {});
        agent.stays_down(&core, &mut owner).await;

        own_reset_comes(&core, first);
        check_gates(&core, &agent.pair.project);
        agent.stays_down(&core, &mut owner).await;
        assert!(terminal_generation(&core, agent.terminal(), 2).is_none());
    }
}

/// Event: the client of the account is asked at every look and answers, and the service gives it no
/// numbers. On Windows the core does not ask Claude Code (usage.md 2.2).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_is_asked_and_gives_no_usable_numbers_ends_the_wait_the_same_way() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "reading_min_interval_ms = 1\nrecovery_confirm_ms = 5000\nrecovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    pack_git(&core, true);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    let second = &agent.pair.second;
    let asked = |from: i64| {
        let asked = core.asked.lock().unwrap();
        (asked.iter())
            .any(|(at, what)| *at >= from && what.contains("its limits") && what.contains("second"))
    };
    agent.waits(&core, &mut owner, now() + 2 * HOUR).await;

    let from = now();
    ends(&core, agent.terminal(), || unread(&core, second));
    agent.tried(&mut owner, "reading_unknown", from).await;
    assert!(asked(from), "the first look asks");
    let from = now();
    later(&core, agent.terminal(), (60, 60), || {});
    agent.stays_down(&core, &mut owner).await;
    assert!(asked(from), "the last look asks");
    let row = store(&core).lock().unwrap().account(&second.id).unwrap();
    let row = row.unwrap();
    assert!(!crate::accounts::claude_usage::gets_no_numbers(&row));
}

/// Event: the account has had a turn since, so its limits are known again before the hour is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_numbers_within_the_hour_start_the_agent_there() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    approve_claude_copy(
        &core,
        &agent.pair.project,
        &[&agent.pair.first, &agent.pair.second],
    );
    let second = &agent.pair.second;
    agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
    let from = now();
    ends(&core, agent.terminal(), || unread(&core, second));
    agent.tried(&mut owner, "reading_unknown", from).await;

    later(&core, agent.terminal(), (45, 45), || {
        second.reading(&core, 20, now() + HOUR);
    });
    agent.goes_on(&core).await;
    assert_eq!(traced(&core, &[UNKNOWN]), 0);
}

/// Event: the computer starts again within the hour, or is off when it ends, or the core stops in
/// its last try. That one is not made again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_neither_begins_the_hour_again_nor_tells_of_its_end_twice() {
    for (times, tries) in [((90, 45), 2), ((66, 64), 1)] {
        let mut core = core();
        let mut owner = core.owner().await;
        let agent = Agent::idle(&core, &mut owner).await;
        agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
        let from = now();
        ends(&core, agent.terminal(), || {
            unread(&core, &agent.pair.second)
        });
        agent.tried(&mut owner, "reading_unknown", from).await;
        failed_tries(&core, 1).await;
        let before = kept(&core, agent.terminal());
        assert!(before[0]["unread_since"].is_string(), "{before:?}");

        drop(owner);
        core.restart();
        looks(&core).await;
        assert_eq!(kept(&core, agent.terminal()), before);
        assert_eq!(traced(&core, &[TRIED]), 1);

        later(&core, agent.terminal(), times, || {});
        let mut owner = core.owner().await;
        agent.stays_down(&core, &mut owner).await;
        assert_eq!(traced(&core, &[TRIED]), tries);
        let end = kept(&core, agent.terminal());

        drop(owner);
        core.restart();
        looks(&core).await;
        assert_eq!(kept(&core, agent.terminal()), end);
        assert_eq!(traced(&core, &[UNKNOWN]), 1);
        assert_eq!(traced(&core, &[TRIED]), tries);
        assert_no_launch(&core);
    }
}

/// Event: the core stops within a look. The time of the next one is written before the look, so the
/// core that starts then goes on with the same hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_that_is_cut_does_not_lose_the_wait() {
    let mut core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    approve_claude_copy(
        &core,
        &agent.pair.project,
        &[&agent.pair.first, &agent.pair.second],
    );
    let second = &agent.pair.second;
    agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
    let from = now();
    ends(&core, agent.terminal(), || unread(&core, second));
    agent.tried(&mut owner, "reading_unknown", from).await;
    failed_tries(&core, 1).await;

    let id = agent.terminal()["id"].as_str().unwrap();
    let gate = core.service().pty.park_try_of(id);
    let from = now();
    let first = later(&core, agent.terminal(), (30, 30), || {});
    let parked = gate.parks_within(BOUND);
    let within = kept(&core, agent.terminal());
    gate.open();
    assert!(parked, "no try");
    let next = within[0]["until"].as_str().and_then(parse_limit_timestamp);
    assert!(
        next.is_some_and(|next| next > from && next <= now() + 5 * MINUTE),
        "the wait is lost within the look: {within:?}"
    );
    let first = json!(timestamp(first));
    assert_eq!(within[0]["unread_since"], first, "the hour begins again");
    failed_tries(&core, 2).await;

    // What stood in the store when the core stopped within that look.
    let write = "UPDATE account_move_blocks SET skipped = ?2
                 WHERE terminal_id = ?1 AND cleared_at IS NULL";
    let stood = json!(within).to_string();
    {
        let store = store(&core);
        let _held = store.lock().unwrap();
        assert_eq!(core.db().execute(write, params![id, stood]).unwrap(), 1);
    }
    drop(owner);
    core.restart();
    looks(&core).await;
    let after = kept(&core, agent.terminal());
    assert_eq!(after, within);
    assert_eq!(after[0]["unread_since"], first, "the hour begins again");
    ends(&core, agent.terminal(), || {
        second.reading(&core, 20, now() + HOUR);
    });
    agent.goes_on(&core).await;
    assert_eq!(traced(&core, &[UNKNOWN]), 0);
}

/// Event: the computer slept through a look, which so comes two minutes before the end of the hour,
/// and the core stops within it. The account has numbers when the core looks at it next, after the
/// hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_look_that_is_cut_is_not_taken_for_the_last_one() {
    let mut core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    approve_claude_copy(
        &core,
        &agent.pair.project,
        &[&agent.pair.first, &agent.pair.second],
    );
    let second = &agent.pair.second;
    agent.waits(&core, &mut owner, now() + 2 * HOUR).await;
    let from = now();
    ends(&core, agent.terminal(), || unread(&core, second));
    agent.tried(&mut owner, "reading_unknown", from).await;
    failed_tries(&core, 1).await;

    let id = agent.terminal()["id"].as_str().unwrap();
    let gate = core.service().pty.park_try_of(id);
    let first = later(&core, agent.terminal(), (58, 45), || {});
    let parked = gate.parks_within(BOUND);
    let within = kept(&core, agent.terminal());
    gate.open();
    assert!(parked, "no try");
    failed_tries(&core, 2).await;

    // What stood in the store when the core stopped within that look.
    let stands = |core: &Core, skipped: &[Value]| {
        let store = store(core);
        let _held = store.lock().unwrap();
        let write = "UPDATE account_move_blocks SET skipped = ?2
                     WHERE terminal_id = ?1 AND cleared_at IS NULL";
        let written = params![id, json!(skipped).to_string()];
        assert_eq!(core.db().execute(write, written).unwrap(), 1);
    };
    stands(&core, &within);
    drop(owner);
    core.restart();
    looks(&core).await;
    assert_eq!(kept(&core, agent.terminal()), within);

    // Six minutes later.
    let next = within[0]["until"].as_str().and_then(parse_limit_timestamp);
    let next = next.unwrap() - first;
    println!("the time written before the late look: {} s", next / 1000);
    second.reading(&core, 20, now() + HOUR);
    let mut stood = within;
    let first = now() - 64 * MINUTE;
    stood[0]["unread_since"] = json!(timestamp(first));
    stood[0]["until"] = json!(timestamp(first + next));
    stands(&core, &stood);
    looks(&core).await;
    assert_eq!(traced(&core, &[UNKNOWN]), 0, "given up without a look");
    agent.goes_on(&core).await;
    assert_eq!(traced(&core, &[UNKNOWN]), 0);
}

/// Event: a third account has room, and its client does not say who is signed in, to the end of an
/// hour of its own. The person hears of it when nothing else is to come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn beside_a_silent_client_the_end_of_the_hour_is_told_once() {
    let core = core();
    let mut owner = core.owner().await;
    let agent = Agent::idle(&core, &mut owner).await;
    let (first, second) = (&agent.pair.first, &agent.pair.second);
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 20, now() + 3 * HOUR);
    fs::write(third.home.join("auth-method"), "silent").unwrap();
    core.service().accounts.proofs.age(MINUTE);
    nearly_used(&core, second, 94, now() + 2 * HOUR);
    agent.plan(&core, &[first, second, &third], true);
    agent.at_its_limit(&core);
    let terminal = agent.terminal();
    says(&core, terminal, second, "the kept reserve", |skip| {
        skip["reason"] == "slowed" && skip["until"].is_string()
    })
    .await;
    says(&core, terminal, &third, "the silent client", |skip| {
        skip["unanswered"].is_object()
    })
    .await;

    ends(&core, terminal, || unread(&core, second));
    says(&core, terminal, second, "the unread account", |skip| {
        skip["unread_since"].is_string()
    })
    .await;
    says(&core, terminal, &third, "its last question", |skip| {
        skip["unanswered"].is_object() && skip["until"].is_null()
    })
    .await;
    looks(&core).await;
    assert_eq!(traced(&core, &[UNKNOWN, SILENT]), 0);

    later(&core, terminal, (60, 60), || {});
    says(&core, terminal, second, "the end of the hour", given_up).await;
    wait("the notice of the end", || {
        (traced(&core, &[UNKNOWN, SILENT]) > 0).then_some(())
    })
    .await;
    looks(&core).await;
    assert_eq!(traced(&core, &[SILENT]), 1);
    assert_eq!(traced(&core, &[UNKNOWN]), 0);
    assert_no_launch(&core);
}

/// Event: the agent stopped at the limit by itself, and Claude Code waits there for the reset. Nobody
/// has to start it, so its tab only stops naming a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_agent_loses_the_time_at_the_end_of_the_hour_without_a_notice() {
    let core = core();
    let mut owner = core.owner().await;
    let mut agent = Agent::idle(&core, &mut owner).await;
    nearly_used(&core, &agent.pair.second, 94, now() + 2 * HOUR);
    let terminal = agent.terminal().clone();
    let session = agent.launch.session.clone();
    let told = |event: &str, more: Value| {
        let mut payload =
            json!({"hook_event_name":event, "session_id":session, "prompt_id":"turn"});
        let payload_fields = payload.as_object_mut().unwrap();
        payload_fields.extend(more.as_object().unwrap().clone());
        payload
    };
    let begins = told("UserPromptSubmit", json!({"prompt":"Go on"}));
    hook(&mut agent._peer, &terminal, "UserPromptSubmit", begins).await;
    let stops = told("StopFailure", json!({"error":"rate_limit"}));
    hook(&mut agent._peer, &terminal, "StopFailure", stops).await;
    wait("the stop at the limit", || {
        (adapter(&core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let window = json!({"used_percentage":100, "resets_at":(now() + 3 * HOUR) / 1000});
    let payload = json!({"session_id":session, "prompt_id":"turn",
        "rate_limits":{"five_hour":window}});
    let line = json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }});
    agent._peer.send(&line).await;
    let second = &agent.pair.second;
    says(&core, &terminal, second, "the kept reserve", |skip| {
        skip["reason"] == "slowed" && skip["until"].is_string()
    })
    .await;

    ends(&core, &terminal, || unread(&core, second));
    says(&core, &terminal, second, "the unread account", |skip| {
        skip["unread_since"].is_string() && skip["until"].is_string()
    })
    .await;
    later(&core, &terminal, (60, 60), || {});
    says(&core, &terminal, second, "the end of the hour", given_up).await;
    looks(&core).await;
    let tab = tab(&mut owner, &agent.pair.project, &terminal).await;
    assert_eq!(tab["state"], "running", "{tab}");
    let skipped = tab["account_move_blocked"]["skipped"].as_array().unwrap();
    assert!(skipped.iter().any(given_up), "{tab}");
    assert_eq!(traced(&core, &[UNKNOWN, SILENT]), 0);
    assert!(move_states(&core, &terminal).is_empty());
    assert_no_launch(&core);
}
