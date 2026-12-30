//! What the store refuses for a moment stays owed: another program holds the database, and what the
//! core has seen by then is written once that program lets go (ADE-918).
use ade_platform::Signal;

use super::{holds::store, *};
use crate::pty::tests_hook;

const REFUSED: &str = "terminal.finalize_failed";
const HELD_BACK: &str = "adapter.report.refused.store_unavailable";
const TAKEN: &str = "adapter.report.accepted";

/// When the core has traced this, oldest first.
fn traces(core: &Core, marker: &str) -> Vec<Duration> {
    let trace = core.trace.0.lock().unwrap();
    let is_it = |stage: &Stage| matches!(stage, Stage::Core(seen) if *seen == marker);
    let seen = trace.iter().filter(|event| is_it(&event.stage));
    seen.map(|event| event.at).collect()
}

/// From here on the store takes everything but the end of a generation, until the trigger goes. It
/// is changed under the core's own lock, since the core reads a row and saves it whole.
fn refuse_ends(core: &Core) {
    change(
        core,
        "CREATE TRIGGER refused BEFORE UPDATE ON generations
         WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
}

fn change(core: &Core, sql: &str) {
    let store = store(core);
    let _held = store.lock().unwrap();
    core.db().execute_batch(sql).unwrap();
}

struct Agent {
    owner: Client,
    started: Value,
    launch: Launch,
    peer: Client,
    /// Last, so it stops once the connections above have closed.
    core: Core,
}

impl Agent {
    async fn new() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = core.account(&mut owner).await;
        let (started, launch) = core
            .launch(&mut owner, &project, &account, "worker", "worker")
            .await;
        let peer = verified_claude(&core, &started["terminal"], &launch, false).await;
        Self {
            owner,
            started,
            launch,
            peer,
            core,
        }
    }

    fn tab(&self) -> &str {
        self.started["terminal"]["id"].as_str().unwrap()
    }

    /// The client's process ends by itself.
    fn quits(&self) {
        tests_hook::tree(&self.core.service().pty, self.tab())
            .signal(Signal::Terminate)
            .unwrap();
    }

    async fn reports(&mut self, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.launch.session);
        hook(&mut self.peer, &self.started["terminal"], event, payload).await;
    }

    /// The client draws its status line.
    async fn shows(&mut self, mut payload: Value) {
        payload["session_id"] = json!(self.launch.session);
        let terminal = &self.started["terminal"];
        let status = json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal["id"], "generation": terminal["generation"],
            "source": "claude_statusline", "event": null, "payload": payload,
            "truncated": false, "payload_bytes": payload.to_string().len(),
        }});
        self.peer.send(&status).await;
    }

    async fn held_back(&self, times: usize) {
        wait("a report to be refused", || {
            (traces(&self.core, HELD_BACK).len() >= times).then_some(())
        })
        .await;
    }

    /// Whether the store says that the ended generation stood at its limit.
    fn ended_at_limit(&self) -> rusqlite::Result<i64> {
        let mark = "SELECT at_limit FROM recovery_marks WHERE terminal_id = ?1 AND generation = 1";
        let db = self.core.db();
        db.query_row(mark, [self.tab()], |row| row.get(0))
    }

    fn state(&self) -> Value {
        adapter(&self.core, &self.started["terminal"]).unwrap()["binding"]["state"].clone()
    }

    /// The reason and the time of the end, once the store has it.
    fn end(&self) -> Option<(String, i64)> {
        let end = "SELECT end_reason, ended_at FROM generations
                   WHERE terminal_id = ?1 AND n = 1 AND ended_at IS NOT NULL";
        let read = |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?));
        self.core.db().query_row(end, [self.tab()], read).ok()
    }

    async fn refused(&self, times: usize) -> Vec<Duration> {
        wait("the refused ends", || {
            let refused = traces(&self.core, REFUSED);
            (refused.len() >= times).then_some(refused)
        })
        .await
    }

    async fn ended(&self) -> (String, i64) {
        wait("the end in the store", || self.end()).await
    }
}

/// Event: an agent quits while another program holds the database for seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_that_ends_beside_a_held_store_ends_in_the_store_too() {
    let agent = Agent::new().await;
    let held = agent.core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    agent.quits();
    agent.refused(2).await;
    let let_go = now();
    held.execute_batch("ROLLBACK;").unwrap();
    let (reason, at) = agent.ended().await;
    assert_eq!(reason, "exited");
    // The tries are a second apart, and the end keeps the time of the first.
    let before = let_go - at;
    assert!(
        before >= 900,
        "the end is dated {before} ms before the release"
    );
    // Between two tries everybody else has the store.
    let refused = agent.refused(1).await;
    for pair in refused.windows(2) {
        let pause = pair[1] - pair[0];
        assert!(pause >= Duration::from_secs(1), "tried after {pause:?}");
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let after = traces(&agent.core, REFUSED);
    assert_eq!(after.len(), refused.len(), "tried after the end was stored");
}

/// Event: a person stops an agent, and the store refuses the end when the process is gone already.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_whose_end_was_refused_does_not_become_an_exit() {
    let mut agent = Agent::new().await;
    refuse_ends(&agent.core);
    let stop = stop(&agent.started);
    let stopped = agent
        .owner
        .mutation("agent.stop", stop, Uuid::now_v7())
        .await;
    assert!(stopped["error"].is_object(), "{stopped}");
    // The watch of the tab has tried it too.
    agent.refused(1).await;
    assert_eq!(agent.end(), None);
    change(&agent.core, "DROP TRIGGER refused;");
    assert_eq!(agent.ended().await.0, "closed");
}

/// Event: an agent quits at its limit, and the store takes the agent's own end but not the tab's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_is_written_on_a_later_try_still_knows_the_limit() {
    let mut agent = Agent::new().await;
    agent
        .reports("UserPromptSubmit", json!({"prompt": "Fix the build"}))
        .await;
    agent
        .reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the limit", || (agent.state() == "at_limit").then_some(())).await;
    refuse_ends(&agent.core);
    agent.quits();
    agent.refused(1).await;
    assert_eq!(agent.state(), "ended", "the first write went through");
    change(&agent.core, "DROP TRIGGER refused;");
    assert_eq!(agent.ended().await.0, "exited");
    assert_eq!(agent.ended_at_limit(), Ok(1));
}

/// Event: an agent comes to its limit beside a held database, and a person stops it as soon as the
/// database is free. The tab itself looks at what it owes a second later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_comes_after_what_the_agent_has_reported() {
    let mut agent = Agent::new().await;
    agent
        .reports("UserPromptSubmit", json!({"prompt": "Fix the build"}))
        .await;
    wait("the turn", || (agent.state() == "running").then_some(())).await;
    let held = agent.core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    agent
        .reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    agent.held_back(1).await;
    held.execute_batch("ROLLBACK;").unwrap();
    let stop = stop(&agent.started);
    let stopped = agent
        .owner
        .mutation("agent.stop", stop, Uuid::now_v7())
        .await;
    ok(&stopped);
    assert_eq!(agent.end().unwrap().0, "closed");
    assert_eq!(agent.ended_at_limit(), Ok(1));
}

/// Event: the disk is full when an agent quits, and has room again later. No other program holds the
/// database, so the core asks less and less often, and does not give up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_the_store_refuses_by_itself_is_tried_less_and_less_often() {
    let agent = Agent::new().await;
    refuse_ends(&agent.core);
    agent.quits();
    let refused = agent.refused(3).await;
    for (tried, least) in refused.windows(2).zip([1, 2]) {
        let pause = tried[1] - tried[0];
        assert!(pause >= Duration::from_secs(least), "tried after {pause:?}");
    }
    assert_eq!(traces(&agent.core, "terminal.end_refused").len(), 1);
    change(&agent.core, "DROP TRIGGER refused;");
    assert_eq!(agent.ended().await.0, "exited");
}

/// Event: another program takes the database between the two writes of one report: the account's
/// limits, which the client's status line shows once for an answer, and the agent's own state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_line_refused_between_its_two_writes_leaves_both_in_the_store() {
    let mut agent = Agent::new().await;
    let taken = traces(&agent.core, TAKEN).len();
    let held = agent.core.db();
    let between = tests_hook::park_report_of(agent.tab());
    let window = json!({"used_percentage": 40, "resets_at": now() / 1000 + 3600});
    agent
        .shows(json!({
            "prompt_id": "turn", "context_window": {"used_percentage": 30},
            "rate_limits": {"five_hour": window},
        }))
        .await;
    assert!(between.parks_within(BOUND), "waiting for the first write");
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    between.open();
    agent.held_back(1).await;
    held.execute_batch("ROLLBACK;").unwrap();

    wait("the report to be taken", || {
        (traces(&agent.core, TAKEN).len() > taken).then_some(())
    })
    .await;
    let state = adapter(&agent.core, &agent.started["terminal"]).unwrap();
    assert_eq!(state["context_used_percent"], 30, "{state}");
    let used = "SELECT json_extract(reading, '$.windows[0].used_percent') FROM account_readings";
    let used: rusqlite::Result<i64> = agent.core.db().query_row(used, [], |row| row.get(0));
    assert_eq!(used, Ok(40));
}

/// Event: a turn begins and ends while another program holds the database. The client's hooks say
/// so once each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reports_beside_a_held_store_are_taken_once_each_and_in_order() {
    let mut agent = Agent::new().await;
    wait("verification traced", || {
        (traces(&agent.core, TAKEN).len() == 1).then_some(())
    })
    .await;
    let pending = tests_hook::park_at("before the accepted report trace", agent.tab());
    let prompt = |text: &str| json!({"prompt": text});
    agent
        .reports("UserPromptSubmit", prompt("Fix the build"))
        .await;
    wait("the turn", || (agent.state() == "running").then_some(())).await;
    assert!(pending.parks_within(BOUND));
    let taken = traces(&agent.core, TAKEN).len();
    println!(
        "ADE1167 before marker running={} taken={taken}",
        agent.state()
    );
    pending.open();

    let held = agent.core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    agent.reports("UserPromptSubmit", prompt("And push")).await;
    agent.reports("Stop", json!({})).await;
    wait("both reports to be refused", || {
        (traces(&agent.core, HELD_BACK).len() >= 2).then_some(())
    })
    .await;
    assert_eq!(agent.state(), "running");
    // A try of the tab's own while the store is still held takes neither.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(traces(&agent.core, TAKEN).len(), taken);
    let let_go = timestamp(now());
    held.execute_batch("ROLLBACK;").unwrap();

    // The other way round, the agent would be at work.
    wait("the end of the turn", || {
        (agent.state() == "waiting_input").then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(agent.state(), "waiting_input");
    assert_eq!(traces(&agent.core, TAKEN).len(), taken + 2);
    let binding = adapter(&agent.core, &agent.started["terminal"]).unwrap()["binding"].clone();
    // The turn ended when the client said so, not when the store heard of it.
    let since = binding["state_since"].as_str().unwrap();
    assert!(since < let_go.as_str(), "{since}, let go at {let_go}");
}
