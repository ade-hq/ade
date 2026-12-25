//! What the tab shows of the work that Claude Code names at the end of a turn (docs/contracts/
//! tasks.md 9.2). It is there for the person alone: what the core itself does beside such work is
//! in `own_command.rs` and the cases of `Stop`.

use super::*;
use crate::wire::agents::AdapterVerification;

const CHECKS: &str = "ade event wait --ci 3333333333333333333333333333333333333333";

fn task(id: &str, kind: &str, command: &str) -> Value {
    json!({"id": id, "type": kind, "status": "running", "command": command})
}

/// The turn ends, and this goes on.
fn leaves(core: &Core, agent: &Agent, tasks: &[Value]) {
    let named = json!({"background_tasks": tasks, "session_crons": []});
    agent.reports(core, "Stop", named);
}

/// A role in Claude Code's terminal whose first turn runs.
async fn busy(core: &Core, team: &mut Team, set: &str) -> Agent {
    let agent = team.starts(core, set, set).await;
    until("the verified session", || {
        agent.adapter(core).binding.session.verification == AdapterVerification::Verified
    })
    .await;
    agent.begins(core, "Push and wait for the checks");
    agent
}

/// A window that knows every reason of a wait.
async fn window(core: &Core) -> Client {
    let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
    core.hello(core.owner_pid, None, &features).await.0
}

async fn shown(window: &mut Client, agent: &Agent) -> Value {
    let list = window.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == agent.terminal());
    tab.unwrap().clone()
}

fn command(since: i64) -> Value {
    json!({"kind": "command", "since": timestamp(since)})
}

/// Event: a worker has pushed and waits for its checks, and the person takes it for finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_is_shown_from_the_end_of_the_turn_until_it_is_named_no_more() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = busy(&core, &mut team, "worker").await;
    let mut window = window(&core).await;
    assert_eq!(
        shown(&mut window, &worker).await["background"],
        Value::Null,
        "a turn runs"
    );
    let checks = [task("b1", "shell", "gh run watch 1")];
    leaves(&core, &worker, &checks);
    let since = worker.since(&core);
    let tab = shown(&mut window, &worker).await;
    assert_eq!(tab["agent"]["state"], "waiting_input");
    assert_eq!(tab["background"], command(since));
    // Claude Code confirms idle beside it all the same.
    let idle = json!({"notification_type": "idle_prompt"});
    worker.reports(&core, "Notification", idle);
    let tab = shown(&mut window, &worker).await;
    assert_ne!(tab["agent"]["idle_confirmed_at"], Value::Null);
    assert_eq!(tab["background"], command(since));

    // The person writes meanwhile. The same command keeps its time.
    passed(since).await;
    worker.begins(&core, "How far is it?");
    assert_eq!(
        shown(&mut window, &worker).await["background"],
        Value::Null,
        "a turn runs"
    );
    leaves(&core, &worker, &checks);
    assert!(worker.since(&core) > since);
    assert_eq!(
        shown(&mut window, &worker).await["background"],
        command(since)
    );

    // Another hook lets the client go on, and at its next end the command is over. The state is the
    // same, and an open window hears of it.
    let mut watches = team.owner;
    let subscribe = json!({"topics": ["terminals"], "snapshot": true});
    let subscribed = watches.req("events.subscribe", subscribe).await;
    assert_eq!(
        ok(&subscribed)["snapshot"]["terminals"][0]["background"],
        command(since)
    );
    let state = worker.adapter(&core).binding.state_since;
    worker.stops(&core);
    assert_eq!(worker.adapter(&core).binding.state_since, state);
    loop {
        let event = watches.read().await;
        let tab = &event["data"]["terminal"];
        if tab["id"] == worker.terminal() && tab.get("background").is_none() {
            break;
        }
    }
    assert_eq!(shown(&mut window, &worker).await["background"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_oldest_command_is_shown_before_a_subagent_or_a_monitor() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = busy(&core, &mut team, "worker").await;
    let mut window = window(&core).await;
    let helps = task("a1", "subagent", "");
    let watches = task("m1", "monitor", "");
    let build = task("b1", "shell", "npm run build");
    let checks = task("b2", "shell", "gh run watch 1");
    for (tasks, kind) in [
        (vec![helps.clone()], "unknown"),
        (vec![watches], "unknown"),
        (vec![helps.clone(), build.clone()], "command"),
    ] {
        leaves(&core, &worker, &tasks);
        let tab = shown(&mut window, &worker).await;
        assert_eq!(tab["background"]["kind"], kind, "{tasks:?}");
    }
    let since = worker.since(&core);
    passed(since).await;
    leaves(&core, &worker, &[helps, checks, build]);
    assert_eq!(
        shown(&mut window, &worker).await["background"],
        command(since)
    );
}

/// Event: an agent waits for its checks by adehq's own command. A wait for the mail alone is open
/// all day and says nothing. Only the tab tells the two apart in a role that keeps no wait open:
/// there the core takes both for work, as before (tasks.md 2.4, point 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_checks_is_shown_and_a_wait_for_the_mail_is_not() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut window = window(&core).await;
    for (set, mail_alone) in [
        ("worker", OwnWork::Nothing),
        // The single agent of a project has no team that writes to it.
        ("agent", OwnWork::GoesOn),
    ] {
        let agent = busy(&core, &mut team, set).await;
        for (line, kind, work) in [
            ("ade event wait", Value::Null, mail_alone),
            (CHECKS, json!("command"), OwnWork::GoesOn),
            (
                "ade event wait --task SHOP-12",
                json!("command"),
                OwnWork::GoesOn,
            ),
        ] {
            leaves(&core, &agent, &[task("b1", "shell", line)]);
            let tab = shown(&mut window, &agent).await;
            assert_eq!(tab["background"]["kind"], kind, "{set}: {line}");
            let turn = agent.adapter(&core).turn;
            assert_eq!(turn.own_work(), work, "{set}: {line}");
            assert_eq!(turn.command_since(), None, "{set}: {line}");
        }
    }
}

/// Whatever waits for the person is said first, and after an error nothing is known of the command.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_waits_for_the_person_does_not_show_its_command() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let worker = busy(&core, &mut team, "worker").await;
    let mut window = window(&core).await;
    let server = [task("b1", "shell", "npm run dev")];
    leaves(&core, &worker, &server);
    let since = worker.since(&core);

    worker.finds_no_account(&core, &team);
    let tab = shown(&mut window, &worker).await;
    assert_eq!(tab["agent"]["state"], "waiting_input");
    assert_eq!(tab["waits"]["reason"], "move_blocked", "{tab}");
    assert_eq!(tab["background"], Value::Null);
    core.db()
        .execute("UPDATE account_move_blocks SET cleared_at = 1", [])
        .unwrap();
    let tab = shown(&mut window, &worker).await;
    assert_eq!(tab["waits"], Value::Null, "{tab}");
    assert_eq!(tab["background"], command(since));

    // An unread letter has its row and its card. The state of the agent stands beside it.
    let to = json!({"kind": "role", "role_id": worker.started["role"]["id"]});
    let letter = json!({"project_id": team.project, "to": to, "text": "Count the views, too"});
    let sent = team.owner.mutation("mail.send", letter, Uuid::now_v7());
    ok(&sent.await);
    let service = core.service();
    let later = now() + 2 * MINUTE;
    assert!(
        service
            .pty
            .test_look_for_wait(&service, worker.terminal(), later)
    );
    let tab = shown(&mut window, &worker).await;
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_eq!(tab["background"], command(since));

    let asks = json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": []}});
    for (event, payload, state) in [
        ("PermissionRequest", asks, "waiting_approval"),
        (
            "StopFailure",
            json!({"error": "server_error"}),
            "waiting_input",
        ),
        ("StopFailure", json!({"error": "rate_limit"}), "at_limit"),
    ] {
        passed(now()).await;
        worker.begins(&core, "Go on");
        leaves(&core, &worker, &server);
        assert_eq!(
            shown(&mut window, &worker).await["background"],
            command(since)
        );
        if event == "StopFailure" {
            worker.begins(&core, "Go on");
        }
        worker.reports(&core, event, payload);
        let tab = shown(&mut window, &worker).await;
        assert_eq!(tab["agent"]["state"], state, "{event}");
        assert_eq!(tab["background"], Value::Null, "{event}: {tab}");
    }
}
