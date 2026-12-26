//! A wait looks by the earliest known reset of any account of its plan and names it. A reset that
//! only time proves gives one start at a time (docs/contracts/recovery.md, limits and resets).
use chrono::{Local, TimeZone};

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
        // The one that stands behind says no time: it can go on long before the other reset.
        let behind = recovery(&mut owner, &pair.project, second).await;
        assert_eq!(behind["waiting"], "limit", "{behind}");
        assert_eq!(behind["reset_at"], Value::Null, "{behind}");
        assert_eq!(behind["reset_account_id"], Value::Null, "{behind}");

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

/// Every waiting recovery looks now.
fn looks_now(core: &Core) {
    later(core, || {
        let due = "UPDATE recovery_episodes SET due_at = ?1 WHERE state = 'waiting'";
        core.db().execute(due, [now()]).unwrap();
    });
}

/// What the list of what waits says of the agent's tab: `null` when it says nothing.
async fn said_of_tab(owner: &mut Client, project: &str, agent: &Agent) -> Value {
    let listed = owner
        .req("terminal.list", json!({"project_id": project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs
        .iter()
        .find(|tab| tab["id"] == agent.started["terminal"]["id"]);
    tab.unwrap()["waits"]["reason"].clone()
}

/// The window of this build, which has words for the wait of a tab whose one try failed: no other
/// connection is sent that wait.
async fn window(core: &Core) -> Client {
    let features: Vec<_> = crate::ipc::control::tests::FEATURES
        .iter()
        .copied()
        .chain(["try_failed_wait"])
        .collect();
    core.hello(core.owner_pid, None, &features).await.0
}

/// The project's PM gives the agent a task. Its own tab is closed after that, so that nothing of
/// its own starts later. Returns the task.
async fn gets_a_task_from_the_pm(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    agent: &Agent,
) -> String {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&launch).await;
    let task = json!({"project_id": pair.project, "kind": "research", "title": "Count the rows"});
    let task = ok(&pm.mutation("task.create", task, Uuid::now_v7()).await)["task"]["id"].clone();
    let to = json!({"kind": "role", "role_id": agent.started["role"]["id"]});
    let given = json!({"task_id": task, "to": to, "purpose": "work"});
    ok(&pm.mutation("task.dispatch", given, Uuid::now_v7()).await);
    ends(core, started["terminal"]["id"].as_str().unwrap()).await;
    task.as_str().unwrap().to_owned()
}

/// Who was told that an agent was not brought back, with the words.
fn failure_letters(core: &Core) -> Vec<String> {
    let db = core.db();
    let sql = "SELECT r.key || ': ' || m.text FROM messages m JOIN roles r ON r.id = m.to_role_id
               WHERE json_extract(m.notice, '$.event') = 'recovery_failed' ORDER BY m.id";
    let mut rows = db.prepare(sql).unwrap();
    rows.query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

async fn letters_reach(core: &Core, count: usize) -> Vec<String> {
    wait("the letter about the failed try", || {
        Some(failure_letters(core)).filter(|letters| letters.len() >= count)
    })
    .await
}

/// The record of the stop on the agent's own work, as whoever reads the task gets it. The task also
/// has the PM's assignment, which carries no such record.
async fn read_end(client: &mut Client, task: &str) -> Value {
    let read = client
        .req("task.get", json!({"task": {"task_id": task}}))
        .await;
    let assignments = ok(&read)["task"]["assignments"].as_array().unwrap();
    let work = assignments.iter().find(|one| one["purpose"] == "work");
    work.unwrap()["worker_ended"].clone()
}

/// What the task says of the stop: its time, its account, whether adehq goes on, a failed try.
async fn said_by_task(client: &mut Client, task: &str) -> Value {
    let ended = read_end(client, task).await;
    json!([
        ended["until"],
        ended["until_account_id"],
        ended["goes_on"],
        ended["try_failed"]
    ])
}

/// The time and the account that the agent's row names.
async fn said_by_row(owner: &mut Client, project: &str, agent: &Agent) -> Value {
    let shown = recovery(owner, project, agent).await;
    json!([shown["reset_at"], shown["reset_account_id"]])
}

/// The other account names no reset any more.
fn date_goes(core: &Core, account: &Account, was: i64) {
    later(core, || {
        account.reading(core, 100, was);
        let unnamed = "UPDATE account_readings
                       SET reading = json_remove(reading, '$.windows[0].resets_at')
                       WHERE account_id = ?1";
        let changed = core.db().execute(unnamed, [&account.id]).unwrap();
        assert_eq!(changed, 1);
    });
    looks_now(core);
}

/// The stored reading of the account is as old as the one that announced a reset is when that reset
/// comes. A younger one than five minutes still says that the account is full.
fn grows_old(core: &Core, account: &Account) {
    let at = now() - 60 * 60 * 1000;
    let aged = "UPDATE account_readings
                SET read_at = ?2, reading = json_set(reading, '$.read_at', ?3)
                WHERE account_id = ?1";
    let changed = later(core, || {
        core.db()
            .execute(aged, params![account.id, at, timestamp(at)])
            .unwrap()
    });
    assert_eq!(changed, 1);
}

/// The one start after the announced time of the agent's own account does not come up, and the other
/// account stays full for `far_after`. Returns once the wait has taken that in, with the task that
/// the PM gave the agent where `tasked`.
async fn fails_beside_a_date(
    core: &Core,
    owner: &mut Client,
    far_after: i64,
    tasked: bool,
    just_read: bool,
) -> (Pair, Agent, i64, Option<String>) {
    let pair = Pair::claude(core, owner, false).await;
    let far = now() + far_after;
    later(core, || pair.second.reading(core, 100, far));
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(core, owner, on, "worker").await;
    let task = match tasked {
        true => Some(gets_a_task_from_the_pm(core, owner, &pair, &agent).await),
        false => None,
    };
    let reset = now() + RESET;
    later(core, || pair.first.reading(core, 100, reset));
    check_gates(core, &pair.project);
    names(owner, &pair.project, &agent, &pair.first, reset).await;
    cannot_be_asked(&[&pair.first, &pair.second]);
    if !just_read {
        grows_old(core, &pair.first);
    }
    comes(core, reset);
    the_try_fails(core, &pair, &agent).await;
    (pair, agent, far, task)
}

/// The start on the agent's own account ends before its session shows. Returns once the wait is
/// back.
async fn the_try_fails(core: &Core, pair: &Pair, agent: &Agent) {
    assert_resume(&last_launch(core), &pair.first, &agent.launch);
    let tab = agent.started["terminal"]["id"].as_str().unwrap();
    wait("the try in its tab", || {
        // The start holds the store until the tab has its process.
        later(core, || {
            let state = "SELECT state FROM terminals WHERE id = ?1";
            let state: String = core.db().query_row(state, [tab], |row| row.get(0)).unwrap();
            (state == "running").then_some(())
        })
    })
    .await;
    ends(core, tab).await;
    // The look after it can be minutes off, and only that look says why the agent waits.
    let role = agent.started["role"]["id"].as_str().unwrap();
    wait("the wait after the try that failed", || {
        let waiting = "SELECT 1 FROM recovery_episodes WHERE role_id = ?1
                       AND closed_at IS NULL AND state = 'waiting' AND attempts >= 1";
        core.db().query_row(waiting, [role], |_| Ok(())).ok()
    })
    .await;
}

/// Longer than a near reset by days.
const DAYS: i64 = 3 * 24 * 60 * 60 * 1000;

/// Events: the one start on the account whose announced reset passed does not come up, while the
/// other account has a reset that is still to come, soon or in some days. The wait names that reset
/// and its account, and nobody is told to start the agent. At that reset the agent starts there. If
/// the account names no reset any more, the person is told that the one try failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_try_still_waits_for_the_dated_reset_of_another_account() {
    for far_after in [2 * RESET, DAYS] {
        for goes in [false, true] {
            let core = core(50);
            let mut owner = core.owner().await;
            let (pair, agent, far, _) =
                fails_beside_a_date(&core, &mut owner, far_after, false, true).await;
            names(&mut owner, &pair.project, &agent, &pair.second, far).await;
            looks_now(&core);
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert_no_launch(&core);
            let mut window = window(&core).await;
            let told = said_of_tab(&mut window, &pair.project, &agent).await;
            assert_ne!(told, "try_failed", "{far_after} {goes}");
            // Nobody stands above this agent: its row says it, and no letter does.
            assert_eq!(failure_letters(&core), Vec::<String>::new());

            if !goes {
                comes(&core, far);
                goes_on(&core, &agent, &pair.second);
                continue;
            }
            grows_old(&core, &pair.first);
            date_goes(&core, &pair.second, far);
            let until = Instant::now() + BOUND;
            while said_of_tab(&mut window, &pair.project, &agent).await != "try_failed" {
                assert!(
                    Instant::now() < until,
                    "waiting for the words of the failed try"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let shown = recovery(&mut owner, &pair.project, &agent).await;
            assert_eq!(shown["reset_at"], Value::Null, "{shown}");
            assert_no_launch(&core);
        }
    }
}

/// Events: the same failed try while the agent has a task from the project's PM. The PM hears once,
/// also across a restart of the core, when adehq starts the agent again and on which account; the
/// agent's row and the task say the same two, the task from the first request after the restart.
/// When that account names no reset any more, the row and the task name none, and the PM hears that
/// the one try failed. The own account's reset is announced long before it comes, or just before:
/// then the letter goes once that reading is old.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pm_is_told_once_when_the_agent_starts_again_and_on_which_account() {
    for (far_after, just_read) in [(2 * RESET, true), (DAYS, false)] {
        let mut core = core(50);
        let mut owner = core.owner().await;
        let (pair, agent, far, task) =
            fails_beside_a_date(&core, &mut owner, far_after, true, just_read).await;
        let task = task.unwrap();
        if just_read {
            names(&mut owner, &pair.project, &agent, &pair.second, far).await;
            grows_old(&core, &pair.first);
            looks_now(&core);
        }

        let local = Local.timestamp_millis_opt(far).unwrap();
        // The day is said when it is another one than this.
        let when = if local.date_naive() == Local::now().date_naive() {
            format!("at {}", local.format("%H:%M"))
        } else {
            local.format("%Y-%m-%d %H:%M").to_string()
        };
        let dated = format!(
            "pm: worker was not started again after the limit reset: the one try failed. adehq \
             will start it again {when} on the account “second”."
        );
        assert_eq!(letters_reach(&core, 1).await, std::slice::from_ref(&dated));
        let named = json!([timestamp(far), pair.second.id, true, null]);
        assert_eq!(said_by_task(&mut owner, &task).await, named);
        let row = json!([timestamp(far), pair.second.id]);
        assert_eq!(said_by_row(&mut owner, &pair.project, &agent).await, row);

        drop(owner);
        core.restart();
        let mut owner = core.owner().await;
        assert_eq!(said_by_task(&mut owner, &task).await, named);
        looks_now(&core);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(failure_letters(&core), std::slice::from_ref(&dated));
        assert_eq!(said_by_task(&mut owner, &task).await, named);
        assert_eq!(said_by_row(&mut owner, &pair.project, &agent).await, row);

        date_goes(&core, &pair.second, far);
        let letters = letters_reach(&core, 2).await;
        assert_eq!(letters[0], dated);
        assert!(
            letters[1].starts_with(
                "pm: worker was not started again after the limit reset: the one try failed. "
            ) && !letters[1].contains("adehq will start"),
            "{letters:?}"
        );
        let failed = json!([null, null, null, true]);
        assert_eq!(said_by_task(&mut owner, &task).await, failed);
        let row = said_by_row(&mut owner, &pair.project, &agent).await;
        assert_eq!(row, json!([null, null]));
        drop(owner);
    }
}

/// Events: the agent's own account has room again before the reset that the wait names, the start
/// there does not come up, and the next try is ten minutes off. The row no longer names that reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_fails_drops_the_reset_that_the_wait_named_before_it() {
    let config = "recovery_confirm_ms = 60000\nrecovery_watch_ms = 200\n\
                  recovery_retry_ms = 600000\nrecovery_tick_ms = 50\n";
    let settings = Some(SAFE_CLAUDE_MANAGED_SETTINGS);
    let core = Core::start_fixture(FakeContainment::Cgroup, config, settings);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    later(&core, || pair.second.reading(&core, 100, now() + DAYS));
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    let reset = now() + RESET;
    later(&core, || pair.first.reading(&core, 100, reset));
    check_gates(&core, &pair.project);
    names(&mut owner, &pair.project, &agent, &pair.first, reset).await;

    later(&core, || pair.first.reading(&core, 20, now() + RESET));
    looks_now(&core);
    the_try_fails(&core, &pair, &agent).await;

    let row = said_by_row(&mut owner, &pair.project, &agent).await;
    assert_eq!(row, json!([null, null]));
    assert_no_launch(&core);
}

/// Events: the agent stands at its own used-up limit and the core is restarted, while the other
/// account of the plan comes free first. Whoever reads the task gets the time and the account
/// that the row names, and then the agent's own reset once the other account names none. No letter
/// about a failed try goes out, and once no wait is there a time that has passed is not said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_reads_the_rows_reset_for_an_agent_that_stopped_at_its_own_limit() {
    let mut core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // The status line names a reset in whole seconds.
    let (sooner, own) = (now() + RESET, (now() + 3 * RESET) / 1000 * 1000);
    later(&core, || pair.second.reading(&core, 100, sooner));
    let on = (pair.project.as_str(), &pair.first);
    let mut agent = agent(&core, &mut owner, on, "worker").await;
    let task = gets_a_task_from_the_pm(&core, &mut owner, &pair, &agent).await;
    let terminal = agent.started["terminal"].clone();
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":agent.launch.session});
    hook(&mut agent._peer, &terminal, "StopFailure", failure).await;
    // That hook alone says no more than a short rate limit: the status line says what is used up.
    let shown = json!({"session_id": agent.launch.session, "prompt_id": "fixture-limit",
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": own / 1000}}});
    let status = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": 1, "source": "claude_statusline",
        "event": null, "payload": shown, "truncated": false,
        "payload_bytes": shown.to_string().len()}});
    agent._peer.send(&status).await;
    wait("the used-up limit", || {
        let binding = &adapter(&core, &terminal)?["binding"];
        (binding["state"] == "at_limit" && binding["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    // Read as used up only now: before the limit is on the tab, a timed look at the gates would
    // stop the agent first.
    later(&core, || pair.first.reading(&core, 100, own));
    // Where adehq moves agents, the stop is told a minute after the limit: that minute has passed.
    later(&core, || {
        let since = "UPDATE generations
                     SET launch = json_set(launch, '$.adapter.binding.state_since', ?2)
                     WHERE terminal_id = ?1";
        let at = timestamp(now() - 2 * 60 * 1000);
        let moved = core
            .db()
            .execute(since, params![terminal["id"].as_str(), at]);
        assert_eq!(moved.unwrap(), 1);
    });
    wait("the stop on the task", || {
        let told = "SELECT 1 FROM task_assignments
                    WHERE task_id = ?1 AND json_extract(worker_ended, '$.reason') = 'at_limit'";
        core.db().query_row(told, [&task], |_| Ok(())).ok()
    })
    .await;
    // While it stands there, the status line's reset is all that is said.
    assert_eq!(shown_line(&mut owner, &task).await, None);
    // The app is updated while the agent stands there: the stop stays on record, and the recovery
    // takes the agent up.
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    names(&mut owner, &pair.project, &agent, &pair.second, sooner).await;

    let ended = read_end(&mut owner, &task).await;
    assert_eq!(ended["reason"], "at_limit", "{ended}");
    assert_eq!(ended["until"], json!(timestamp(sooner)), "{ended}");
    assert_eq!(ended["until_account_id"], json!(pair.second.id), "{ended}");
    // Whoever reads it in a terminal gets the day and the zone, and no account.
    let at = Local.timestamp_millis_opt(sooner).unwrap();
    let line = format!(
        "limit used up, adehq will start the agent again at {}",
        at.format("%Y-%m-%d %H:%M %:z")
    );
    assert_eq!(shown_line(&mut owner, &task).await, Some(line));

    // The other account names no reset any more: the row names the agent's own one, and the task
    // does too, without an account.
    date_goes(&core, &pair.second, sooner);
    names(&mut owner, &pair.project, &agent, &pair.first, own).await;
    let ended = read_end(&mut owner, &task).await;
    assert_eq!(ended["until"], json!(timestamp(own)), "{ended}");
    assert_eq!(ended.get("until_account_id"), None, "{ended}");
    assert_eq!(failure_letters(&core), Vec::<String>::new());

    // The wait is closed, and the time that the stop named has passed.
    later(&core, || {
        let db = core.db();
        let closed = "UPDATE recovery_episodes SET closed_at = ?1 WHERE closed_at IS NULL";
        assert_eq!(db.execute(closed, [now()]).unwrap(), 1);
        let moved =
            "UPDATE task_assignments SET worker_ended = json_set(worker_ended, '$.until', ?1)
                     WHERE task_id = ?2 AND purpose = 'work'";
        let passed = timestamp(now() - 60_000);
        assert_eq!(db.execute(moved, [&passed, &task]).unwrap(), 1);
    });
    let ended = read_end(&mut owner, &task).await;
    assert_eq!(ended["reason"], "at_limit", "{ended}");
    assert_eq!(ended.get("until"), None, "{ended}");
    assert_eq!(shown_line(&mut owner, &task).await, None);
}

/// The stop on the agent's own work as it stands on record, apart from what a reader is told.
fn stored_end(core: &Core, task: &str) -> Value {
    let stored = "SELECT worker_ended FROM task_assignments
                  WHERE task_id = ?1 AND purpose = 'work'";
    let stored: Option<String> = core
        .db()
        .query_row(stored, [task], |row| row.get(0))
        .unwrap();
    stored.map_or(Value::Null, |end| serde_json::from_str(&end).unwrap())
}

/// Claude Code reports a turn that failed at a rate limit, and names no reset with it. Returns the
/// agent's tab.
async fn meets_a_limit(core: &Core, agent: &mut Agent) -> Value {
    let terminal = agent.started["terminal"].clone();
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":agent.launch.session});
    hook(&mut agent._peer, &terminal, "StopFailure", failure).await;
    wait("the limit", || {
        (adapter(core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    terminal
}

/// Events: the agent with a task meets a limit and its process ends, while the other account of the
/// plan comes free first. The record says that it ended; whoever reads the task gets the time and
/// the account that the row names all the same, and the record takes neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_reads_the_rows_reset_for_an_agent_that_is_on_record_as_ended() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (sooner, own) = (now() + RESET, now() + 3 * RESET);
    later(&core, || pair.second.reading(&core, 100, sooner));
    let on = (pair.project.as_str(), &pair.first);
    let mut agent = agent(&core, &mut owner, on, "worker").await;
    let task = gets_a_task_from_the_pm(&core, &mut owner, &pair, &agent).await;
    let terminal = meets_a_limit(&core, &mut agent).await;
    // Read as used up only now: before the limit is on the tab, a timed look at the gates would
    // stop the agent first.
    later(&core, || pair.first.reading(&core, 100, own));
    ends(&core, terminal["id"].as_str().unwrap()).await;
    names(&mut owner, &pair.project, &agent, &pair.second, sooner).await;
    wait("the end on record", || {
        (stored_end(&core, &task)["reason"] == "exited").then_some(())
    })
    .await;

    let ended = read_end(&mut owner, &task).await;
    assert_eq!(ended["reason"], "exited", "{ended}");
    assert_eq!(ended["until"], json!(timestamp(sooner)), "{ended}");
    assert_eq!(ended["until_account_id"], json!(pair.second.id), "{ended}");
    assert_eq!(stored_end(&core, &task).get("until"), None);

    date_goes(&core, &pair.second, sooner);
    names(&mut owner, &pair.project, &agent, &pair.first, own).await;
    let ended = read_end(&mut owner, &task).await;
    assert_eq!(ended["reason"], "exited", "{ended}");
    assert_eq!(ended["until"], json!(timestamp(own)), "{ended}");
    assert_eq!(ended.get("until_account_id"), None, "{ended}");
    assert_eq!(stored_end(&core, &task).get("until"), None);
}

/// Event: the agent with a task ends by itself while its account has room and another account of
/// the plan names a reset. Nothing waits for that reset, and the task names no time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_names_no_time_for_an_agent_that_ended_by_itself() {
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    later(&core, || pair.second.reading(&core, 100, now() + RESET));
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(&core, &mut owner, on, "worker").await;
    let task = gets_a_task_from_the_pm(&core, &mut owner, &pair, &agent).await;
    ends(&core, agent.started["terminal"]["id"].as_str().unwrap()).await;
    wait("the end on record", || {
        (stored_end(&core, &task)["reason"] == "exited").then_some(())
    })
    .await;

    let ended = read_end(&mut owner, &task).await;
    assert_eq!(ended["reason"], "exited", "{ended}");
    assert_eq!(ended.get("until"), None, "{ended}");
    assert_eq!(ended.get("until_account_id"), None, "{ended}");
    let row = said_by_row(&mut owner, &pair.project, &agent).await;
    assert_eq!(row, json!([null, null]));
}

/// What `ade task show` prints of a stop that adehq ends by itself.
async fn shown_line(client: &mut Client, task: &str) -> Option<String> {
    let read = client
        .req("task.get", json!({"task": {"task_id": task}}))
        .await;
    crate::cli::starts_again_line(&ok(&read)["task"])
}

async fn no_wait_is_left(core: &Core) {
    wait("the end of the wait", || {
        let open = "SELECT count(*) FROM recovery_episodes WHERE closed_at IS NULL";
        let open: i64 = core.db().query_row(open, [], |row| row.get(0)).unwrap();
        (open == 0).then_some(())
    })
    .await;
}

/// Events: the account of the agent with a task is used up and names no reset, and the project moves
/// nobody, so adehq stops the agent there. With the recovery of resets the row says that adehq starts
/// the agent again, and the task says it too, to the window and in `ade task show`; without that
/// recovery neither promises anything. The promise ends when the recovery is switched off, when the
/// tries are used up, and once the agent runs again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_says_that_the_agent_starts_again_only_where_its_row_does() {
    for ending in ["never", "switched off", "tries used up", "runs again"] {
        let recovers = ending != "never";
        let core = core(50);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let all = [(&pair.first, None), (&pair.second, None)];
        save_plan(&core, &pair.project, false, &all).await;
        let on = (pair.project.as_str(), &pair.first);
        let agent = agent(&core, &mut owner, on, "worker").await;
        let task = gets_a_task_from_the_pm(&core, &mut owner, &pair, &agent).await;
        let off = json!({"role_id":agent.started["role"]["id"], "on_reboot":false,
            "on_crash":false, "on_reset":false, "authority":"ade", "expect_revision":1});
        if !recovers {
            ok(&owner.req("role.recovery.set", off.clone()).await);
        }
        cannot_be_asked(&[&pair.first]);
        date_goes(&core, &pair.first, now() + RESET);
        check_gates(&core, &pair.project);
        wait("the stop on the task", || {
            (stored_end(&core, &task)["reason"] == "at_limit").then_some(())
        })
        .await;
        if recovers {
            wait("the wait for the limit", || {
                wait_of(&core, &agent).map(|_| ())
            })
            .await;
        } else {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let row = recovery(&mut owner, &pair.project, &agent).await;
        let waits = if recovers { "waiting" } else { "idle" };
        assert_eq!(row["state"], waits, "{row}");
        assert_eq!(row["reset_at"], Value::Null, "{row}");
        let ended = read_end(&mut owner, &task).await;
        assert_eq!(ended["reason"], "at_limit", "{ending} {ended}");
        // The stop counts an end from the window's length. It stands where nobody promises a start,
        // and is not said beside a row that names no time.
        let counted = stored_end(&core, &task)["until"].clone();
        assert!(counted.is_string(), "{ending} {counted}");
        let said = (!recovers).then_some(&counted);
        assert_eq!(ended.get("until"), said, "{ending} {ended}");
        let starts = recovers.then_some(Value::Bool(true));
        assert_eq!(ended.get("starts_again"), starts.as_ref(), "{ended}");
        let line = recovers
            .then_some("limit used up, adehq will start the agent again")
            .map(String::from);
        assert_eq!(shown_line(&mut owner, &task).await, line, "{ending}");
        assert_eq!(stored_end(&core, &task).get("starts_again"), None);
        assert_no_launch(&core);

        match ending {
            "switched off" => {
                ok(&owner.req("role.recovery.set", off).await);
                no_wait_is_left(&core).await;
            }
            "tries used up" => {
                // The account has room again, and no try is left for it.
                later(&core, || {
                    let used = "UPDATE recovery_episodes SET attempts = 3 WHERE closed_at IS NULL";
                    assert_eq!(core.db().execute(used, []).unwrap(), 1);
                });
                later(&core, || pair.first.reading(&core, 20, now() + RESET));
                looks_now(&core);
                no_wait_is_left(&core).await;
                let row = recovery(&mut owner, &pair.project, &agent).await;
                assert_eq!(row["last"]["outcome"], "failed", "{row}");
                assert_no_launch(&core);
            }
            "runs again" => {
                later(&core, || pair.first.reading(&core, 20, now() + RESET));
                looks_now(&core);
                let launch = last_launch(&core);
                assert_resume(&launch, &pair.first, &agent.launch);
                let _peer = resumed(&core, &agent, &launch).await;
            }
            _ => continue,
        }
        let ended = read_end(&mut owner, &task).await;
        assert_eq!(ended.get("starts_again"), None, "{ending} {ended}");
        assert_eq!(shown_line(&mut owner, &task).await, None, "{ending}");
    }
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

/// An agent at the limit of the first account, while both accounts of the plan are full until one
/// and the same time.
async fn full_until_one_time(core: &Core, owner: &mut Client) -> (Pair, Agent, i64) {
    let pair = Pair::claude(core, owner, false).await;
    let reset = now() + RESET;
    later(core, || pair.second.reading(core, 100, reset));
    let on = (pair.project.as_str(), &pair.first);
    let agent = agent(core, owner, on, "worker").await;
    later(core, || pair.first.reading(core, 100, reset));
    check_gates(core, &pair.project);
    (pair, agent, reset)
}

/// Events: two accounts of the plan come free at one time, as resets on the hour do. The wait
/// names the agent's own one, which is tried first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn of_two_resets_at_one_time_the_wait_names_the_agents_own_account() {
    let core = core(50);
    let mut owner = core.owner().await;
    let (pair, agent, reset) = full_until_one_time(&core, &mut owner).await;
    names(&mut owner, &pair.project, &agent, &pair.first, reset).await;
}

/// Writes what the open wait keeps, with no look at work and none to come.
fn rewrite_wait(core: &Core, at: i64, reason: &str) {
    let service = core.service();
    let mut turn = None;
    let until = Instant::now() + BOUND;
    while turn.is_none() {
        assert!(Instant::now() < until, "waiting for the recovery writer");
        std::thread::sleep(Duration::from_millis(20));
        turn = service.recovery.try_writer();
    }
    later(core, || {
        let kept = "UPDATE recovery_episodes
                    SET next_reset = json_set(next_reset, '$.at', ?1), wait_reason = ?2,
                        due_at = ?3, checked_at = ?3
                    WHERE closed_at IS NULL";
        let later = now() + 6 * RESET;
        let changed = core.db().execute(kept, params![at, reason, later]).unwrap();
        assert_eq!(changed, 1);
    });
}

/// Events: the reset that a wait keeps has just come, and no look has written the wait since; then
/// the wait keeps a time to come while the project is paused. The row names neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_names_no_reset_that_has_come_and_none_during_a_pause() {
    let core = core(50);
    let mut owner = core.owner().await;
    let (pair, agent, reset) = full_until_one_time(&core, &mut owner).await;
    names(&mut owner, &pair.project, &agent, &pair.first, reset).await;

    for (at, reason) in [(now(), "limit"), (reset, "project_paused")] {
        rewrite_wait(&core, at, reason);
        let row = recovery(&mut owner, &pair.project, &agent).await;
        assert_eq!(row["waiting"], reason, "{row}");
        assert_eq!(row["reset_at"], Value::Null, "{row}");
        assert_eq!(row["reset_account_id"], Value::Null, "{row}");
    }
    // The same stored pair, with its time to come and nobody to wait for, is named.
    rewrite_wait(&core, reset, "limit");
    names(&mut owner, &pair.project, &agent, &pair.first, reset).await;
}
