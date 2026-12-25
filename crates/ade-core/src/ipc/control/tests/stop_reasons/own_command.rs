//! Claude Code confirms idle beside a command that the agent left running, so a reap by name asks
//! after it (docs/contracts/control.md 7.1 and 8). Every task of a role that is reaped without a
//! name, or that hands its work in, is over, and nobody waits for the command there.

use super::*;
use crate::wire::agents::AdapterVerification;

/// The agent ends its turn and leaves this command running.
fn leaves(core: &Core, agent: &Agent, command: &str) {
    let task = json!({"id": "b1", "type": "shell", "status": "running", "command": command});
    let named = json!({"background_tasks": [task], "session_crons": []});
    agent.reports(core, "Stop", named);
}

/// The client says that it stands idle, which counts only for a session that adehq knows.
async fn idles(core: &Core, agent: &Agent) {
    until("the verified session", || {
        agent.adapter(core).binding.session.verification == AdapterVerification::Verified
    })
    .await;
    let idle = json!({"notification_type": "idle_prompt"});
    agent.reports(core, "Notification", idle);
}

async fn rests(core: &Core, team: &mut Team, agent: &Agent) {
    idles(core, agent).await;
    let rest = json!({"watch": [{"terminal_id": agent.terminal()}], "until": ["at_rest"],
        "wait_ms": 5_000});
    let rests = team.owner.req("terminal.wait", rest).await;
    assert_eq!(ok(&rests)["met"][0]["condition"], "at_rest", "{rests}");
}

/// The answer to `ade role reap` with the role's name.
async fn reaped(team: &mut Team, agent: &Agent, dry_run: bool) -> Value {
    let args = json!({"project_id": team.project, "role_ids": [agent.started["role"]["id"]],
        "dry_run": dry_run});
    ok(&team.owner.req("role.reap", args).await).clone()
}

fn removed(core: &Core, agent: &Agent) -> bool {
    let role = agent.started["role"]["id"].as_str();
    let removed = "SELECT removed_at IS NOT NULL FROM roles WHERE id = ?1";
    let db = core.db();
    db.query_row(removed, [role], |row| row.get(0)).unwrap()
}

/// Event: a worker has pushed and waits for its checks, and the lead takes it for finished.
/// Second event: a worker left a development server running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reap_by_name_waits_an_hour_for_a_command_and_says_so() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = team.worker(&core, "worker").await;
    worker.begins(&core, "Push and wait for the checks");
    leaves(&core, &worker, "gh run watch 1");
    let since = worker.since(&core);
    rests(&core, &mut team, &worker).await;
    let kept = json!({"role_id": worker.started["role"]["id"], "key": "worker",
        "reason": "background", "command_since": timestamp(since),
        "until": timestamp(since + 60 * MINUTE)});
    for dry_run in [true, false] {
        let answer = reaped(&mut team, &worker, dry_run).await;
        assert_eq!(answer["reaped"], json!([]), "{answer}");
        assert_eq!(answer["kept"], json!([kept]), "{answer}");
    }
    // It is only kept, so the person can still write to it.
    let service = core.service();
    let last = || service.pty.test_prompt_last_write(worker.terminal());
    let before = last();
    worker.types(&core, "And the notes?");
    until("the person's line in the tab", || last() != before).await;
    worker.begins(&core, "And the notes?");
    leaves(&core, &worker, "gh run watch 1");
    // Claude Code's idle counts from five seconds after the last input.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    rests(&core, &mut team, &worker).await;

    let hour_ago = "UPDATE generations
        SET launch = json_set(launch, '$.adapter.turn.named.tasks[0].since', ?2)
        WHERE terminal_id = ?1";
    let hour_ago = core
        .db()
        .execute(hour_ago, params![worker.terminal(), now() - 60 * MINUTE]);
    assert_eq!(hour_ago.unwrap(), 1);
    let answer = reaped(&mut team, &worker, false).await;
    assert_eq!(answer["reaped"][0]["key"], "worker", "{answer}");
    assert!(removed(&core, &worker));
}

/// Event: a worker left a development server running hours ago. The tab says so to the person for as
/// long as it runs (tasks.md 9.2), and the core does not take it for work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_of_hours_ago_is_still_shown_and_keeps_no_role() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = team.worker(&core, "worker").await;
    worker.begins(&core, "Start the server");
    leaves(&core, &worker, "npm run dev");
    let since = now() - 5 * 60 * MINUTE;
    let started = "UPDATE generations
        SET launch = json_set(launch, '$.adapter.turn.named.tasks[0].since', ?2)
        WHERE terminal_id = ?1";
    let started = core
        .db()
        .execute(started, params![worker.terminal(), since]);
    assert_eq!(started.unwrap(), 1);
    rests(&core, &mut team, &worker).await;
    let list = team.owner.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == worker.terminal());
    let shown = json!({"kind": "command", "since": timestamp(since)});
    assert_eq!(tab.unwrap()["background"], shown);
    let answer = reaped(&mut team, &worker, false).await;
    assert_eq!(answer["reaped"][0]["key"], "worker", "{answer}");
}

/// Its own wait for the team's mail stands open all the time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reap_by_name_does_not_wait_for_the_wait_for_mail() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = team.worker(&core, "worker").await;
    worker.begins(&core, "Count the rows");
    let mail = json!([{"kind": "mail"}]);
    let _wait = worker.hears(&core, worker.launch.pid, &mail).await;
    leaves(&core, &worker, "ade event wait");
    rests(&core, &mut team, &worker).await;
    let answer = reaped(&mut team, &worker, false).await;
    assert_eq!(answer["reaped"][0]["key"], "worker", "{answer}");
}

/// After Escape the client names nothing, and the tab's processes say what goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reap_by_name_sees_a_command_that_the_client_does_not_name() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mortal = Mortal::install(&mut core);
    let mut team = Team::of(&core).await;
    let worker = team.worker(&core, "worker").await;
    // What runs before the first turn is none of its work.
    worker.begins(&core, "Read the rules");
    worker.types(&core, "build");
    until("the build", || mortal.builds.load(Ordering::Acquire)).await;
    worker.begins(&core, "build");
    let escape = json!({"source": "user", "reason": "interrupt", "via": "terminal"});
    worker.reports(&core, "Interrupt", escape);
    // Claude Code's idle counts from five seconds after the last input.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    rests(&core, &mut team, &worker).await;
    let since = worker.since(&core);
    let answer = reaped(&mut team, &worker, false).await;
    assert_eq!(answer["kept"][0]["reason"], "background", "{answer}");
    assert_eq!(millis(&answer["kept"][0]["command_since"]), since);

    mortal.built.store(true, Ordering::Release);
    until("the end of the build", || {
        worker.adapter(&core).turn.own_work() == OwnWork::Nothing
    })
    .await;
    let answer = reaped(&mut team, &worker, false).await;
    assert_eq!(answer["reaped"][0]["key"], "worker", "{answer}");
}

/// Event: a worker started a server five minutes ago, and the lead closes its task. That look comes
/// only once, so a role kept there would stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_close_of_a_task_reaps_its_worker_beside_a_command() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    // The close leaves alone what the owner has started.
    let started = r#"UPDATE roles SET started_by = '{"kind":"cli"}' WHERE id = ?1"#;
    let role = worker.started["role"]["id"].as_str();
    assert_eq!(core.db().execute(started, [role]).unwrap(), 1);
    let recall = json!({"assignment_id": work.assignment, "why": "Nobody needs it"});
    lead.does("task.recall", recall).await;
    leaves(&core, &worker, "npm run dev");
    rests(&core, &mut team, &worker).await;
    let close = json!({"task_id": work.task, "outcome": "abandoned"});
    lead.does("task.close", close).await;
    until("the removed worker", || removed(&core, &worker)).await;
}

/// The work is handed in, so the stop after it asks after no command.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_that_hands_in_beside_a_command_is_stopped() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    let (worker, work) = at_work(&core, &mut team, &mut lead, "worker").await;
    let (mut client, _) = core.capability(&worker.launch).await;
    let hand_in = json!({"task_id": work.task, "result": "ready", "summary": "Counted",
        "report": "There are seven rows."});
    ok(&client
        .mutation("task.return", hand_in, Uuid::now_v7())
        .await);
    passed(now()).await;
    leaves(&core, &worker, "npm run dev");
    passed(now()).await;
    idles(&core, &worker).await;
    until("the stop after the hand-in", || {
        let ended = "SELECT end_reason IS NOT NULL FROM generations WHERE terminal_id = ?1";
        let db = core.db();
        db.query_row(ended, [worker.terminal()], |row| row.get(0))
            .unwrap()
    })
    .await;
}
