//! A wait looks by the earliest known reset of any account of its plan and names it. A reset that
//! only time proves gives one start at a time (docs/contracts/recovery.md, limits and resets).
use super::*;

/// How long a started agent has for its first answer in a test build, after its session is proved.
const FIRST_TURN: Duration = Duration::from_secs(3);

/// Claude Code is never asked for the limits of an account whose folder holds an organisation's
/// settings, on every system.
fn cannot_be_asked(accounts: &[&Account]) {
    for account in accounts {
        fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    }
}

/// The announced reset comes now, instead of being waited for: every stored place that names it
/// says so, and every wait is due.
fn comes(core: &Core, reset: i64) {
    // A look can still be writing the old time after it lets the store go.
    let service = core.service();
    let mut turn = None;
    let until = Instant::now() + BOUND;
    while turn.is_none() {
        assert!(Instant::now() < until, "waiting for the recovery writer");
        std::thread::sleep(Duration::from_millis(20));
        turn = service.recovery.try_writer();
    }
    later(core, || {
        let db = core.db();
        let at = now();
        for (table, column) in [
            ("recovery_episodes", "wait_due_at"),
            ("recovery_marks", "resets_at"),
            ("account_departures", "until"),
        ] {
            let moved = format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1");
            db.execute(&moved, [reset, at]).unwrap();
        }
        let (was, is) = (timestamp(reset), timestamp(at));
        for (table, column) in [("account_readings", "reading"), ("generations", "launch")] {
            let moved = format!(
                "UPDATE {table} SET {column} = replace({column}, ?1, ?2)
                 WHERE instr({column}, ?1) > 0"
            );
            db.execute(&moved, [&was, &is]).unwrap();
        }
        let due = "UPDATE recovery_episodes SET due_at = ?1 WHERE state = 'waiting'";
        db.execute(due, [at]).unwrap();
    });
}

/// What the screens are told of the agent's recovery.
async fn recovery(owner: &mut Client, project: &str, agent: &Agent) -> Value {
    let response = owner.req("role.list", json!({"project_id":project})).await;
    let roles = ok(&response)["roles"].as_array().unwrap();
    let role = roles
        .iter()
        .find(|role| role["id"] == agent.started["role"]["id"]);
    role.unwrap()["recovery"].clone()
}

/// The wait names this reset on this account.
async fn names(owner: &mut Client, project: &str, agent: &Agent, account: &Account, reset: i64) {
    let until = Instant::now() + BOUND;
    loop {
        let shown = recovery(owner, project, agent).await;
        if shown["reset_account_id"] == json!(account.id) {
            assert_eq!(shown["reset_at"], json!(timestamp(reset)), "{shown}");
            assert_eq!(shown["waiting"], "limit", "{shown}");
            return;
        }
        assert!(Instant::now() < until, "waiting for the reset: {shown}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Two agents at the limit of the first account, which nobody can ask. The second account stays
/// full long after it.
async fn two_behind_one_reset(core: &Core, owner: &mut Client) -> (Pair, [Agent; 2], i64) {
    let pair = Pair::claude(core, owner, false).await;
    let far = now() + 6 * RESET;
    later(core, || pair.second.reading(core, 100, far));
    let on = (pair.project.as_str(), &pair.first);
    let agents = [
        agent(core, owner, on, "one").await,
        agent(core, owner, on, "two").await,
    ];
    let reset = now() + RESET;
    later(core, || pair.first.reading(core, 100, reset));
    check_gates(core, &pair.project);
    for agent in &agents {
        names(owner, &pair.project, agent, &pair.first, reset).await;
    }
    cannot_be_asked(&[&pair.first, &pair.second]);
    (pair, agents, reset)
}

/// The agent that the recovery just started, and the other one.
fn started_first<'a>(agents: &'a [Agent; 2], launch: &Launch) -> (&'a Agent, &'a Agent) {
    let [one, two] = agents;
    if launch.session == one.launch.session {
        (one, two)
    } else {
        (two, one)
    }
}

/// The client of the agent's second generation, its session proved.
async fn resumed(core: &Core, agent: &Agent, launch: &Launch) -> (Value, Client) {
    let terminal = json!({"id":agent.started["terminal"]["id"], "generation":2});
    let peer = verified_claude(core, &terminal, launch, true).await;
    (terminal, peer)
}

/// Events: the announced reset of an account that nobody can ask passes while two agents wait for
/// it. One is started. The other follows when the first one has answered, or, with no answer, a
/// bounded time after its session was proved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_that_time_proves_starts_one_agent_at_a_time() {
    for answers in [true, false] {
        let core = core(50);
        let mut owner = core.owner().await;
        let (pair, agents, reset) = two_behind_one_reset(&core, &mut owner).await;
        let oldest = "SELECT role_id FROM recovery_episodes WHERE closed_at IS NULL
                      ORDER BY opened_at, id LIMIT 1";
        let oldest: String = core.db().query_row(oldest, [], |row| row.get(0)).unwrap();

        comes(&core, reset);
        let launch = last_launch(&core);
        let (first, second) = started_first(&agents, &launch);
        assert_eq!(first.started["role"]["id"], json!(oldest));
        assert_resume(&launch, &pair.first, &first.launch);
        let proving = Instant::now();
        let (terminal, mut peer) = resumed(&core, first, &launch).await;
        if answers {
            // No time releases the second one from here: only the answer can.
            let ahead = timestamp(now() + 6 * RESET);
            let set = "UPDATE generations
                       SET launch = json_set(launch, '$.adapter.binding.session.bound_at', ?1)
                       WHERE terminal_id = ?2 AND n = 2";
            let changed = later(&core, || {
                let terminal = terminal["id"].as_str();
                core.db().execute(set, params![ahead, terminal]).unwrap()
            });
            assert_eq!(changed, 1);
            tokio::time::sleep(FIRST_TURN + Duration::from_secs(1)).await;
        } else {
            tokio::time::sleep(FIRST_TURN / 3).await;
        }
        assert_no_launch(&core);
        // The one that stands behind names the next reset that is still to come.
        let far = recovery(&mut owner, &pair.project, second).await;
        assert_eq!(far["waiting"], "limit", "{far}");
        assert_eq!(far["reset_account_id"], json!(pair.second.id), "{far}");

        if answers {
            let stop = json!({"hook_event_name":"Stop", "session_id":launch.session});
            hook(&mut peer, &terminal, "Stop", stop).await;
        }
        goes_on(&core, second, &pair.first);
        if !answers {
            assert!(proving.elapsed() >= FIRST_TURN, "{:?}", proving.elapsed());
        }
    }
}

/// Events: the one start after the announced time meets the limit. The reset is used up for every
/// agent: nobody else is started on it, and nobody is told that a try of theirs failed. A new time
/// for that account is what the waits name next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_start_uses_the_reset_up_for_every_agent() {
    let core = core(50);
    let mut owner = core.owner().await;
    let (pair, agents, reset) = two_behind_one_reset(&core, &mut owner).await;

    comes(&core, reset);
    let launch = last_launch(&core);
    let (first, second) = started_first(&agents, &launch);
    let (terminal, mut peer) = resumed(&core, first, &launch).await;
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":launch.session});
    hook(&mut peer, &terminal, "StopFailure", failure).await;
    wait("the refusal", || {
        (adapter(&core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    // Longer than an unanswered start holds the account: the refusal holds it for good.
    tokio::time::sleep(FIRST_TURN + Duration::from_secs(1)).await;
    assert_no_launch(&core);
    let shown = recovery(&mut owner, &pair.project, second).await;
    assert_ne!(shown["waiting"], "try_failed", "{shown}");
    assert_eq!(shown["reset_account_id"], json!(pair.second.id), "{shown}");

    let next = now() + RESET;
    later(&core, || pair.first.reading(&core, 100, next));
    names(&mut owner, &pair.project, second, &pair.first, next).await;
    assert_no_launch(&core);
}

/// Event: the announced reset of an account that the agent never ran on passes, and nobody can ask
/// that account. The agent's own account stays full long after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_the_agent_never_ran_on_takes_it_after_its_announced_reset() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + RESET / 2;
    later(&core, || pair.second.reading(&core, 100, reset));
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;
    names(&mut owner, &pair.project, &agent, &pair.second, reset).await;
    cannot_be_asked(&[&pair.first, &pair.second]);
    assert_no_launch(&core);

    comes(&core, reset);
    goes_on(&core, &agent, &pair.second);
}

/// Events: three accounts are used up, the one that resets first is on hold. The wait names the
/// earliest of the accounts that the agent may go on with, and the held one once the hold is off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_names_the_earliest_reset_that_the_agent_may_use() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let client = AccountClient::ClaudeCode;
    let third = Account::register(&core, &mut owner, "third", client, false).await;
    let (sooner, soonest) = (now() + RESET / 2, now() + RESET / 4);
    later(&core, || {
        pair.second.reading(&core, 100, sooner);
        third.reading(&core, 100, soonest);
    });
    let all = [(&pair.first, None), (&pair.second, None), (&third, None)];
    save_plan(&core, &pair.project, true, &all).await;
    let held = hold(&core, &pair.project, &third).await;
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&agent]).await;

    names(&mut owner, &pair.project, &agent, &pair.second, sooner).await;
    lift(&core, &pair.project, &held).await;
    names(&mut owner, &pair.project, &agent, &third, soonest).await;
    assert_no_launch(&core);
}
