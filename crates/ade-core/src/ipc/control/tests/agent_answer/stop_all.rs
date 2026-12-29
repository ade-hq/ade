use super::super::{BOUND, Stage, account_plan::SAFE_CLAUDE_MANAGED_SETTINGS};
use super::*;
use crate::pty::tests_hook::Gate;
use rusqlite::Connection;
use uuid::Uuid;

async fn window(core: &Core) -> Client {
    let wanted = [FEATURES, &[FEATURE]].concat();
    drop(core.owner().await);
    core.hello(core.owner_pid, None, &wanted).await.0
}

async fn asking(
    core: &Core,
    owner: &mut Client,
    project: &str,
    account: &str,
) -> (String, Value, Client) {
    let (started, launch) = core.launch(owner, project, account, "pm", "pm").await;
    let (mut pm, _) = core.capability(&launch).await;
    let args = json!({
        "project_id": project, "role": {"key": "lead", "title": "Lead"},
        "client": "claude_code", "account_id": account, "cwd": {"kind": "project"},
        "control": {"set": "lead"},
    });
    let asked = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    let no = json!({
        "approval_id": asked["error"]["details"]["approval_id"], "decision": "deny",
    });
    (started["role"]["id"].as_str().unwrap().to_owned(), no, pm)
}

async fn send(owner: &mut Client, op: &str, args: Value, op_id: Option<Uuid>) -> u32 {
    owner.id += 1;
    let mut frame = json!({"t": "req", "op": op, "id": owner.id, "args": args});
    if let Some(op_id) = op_id {
        frame["op_id"] = json!(op_id);
    }
    owner.send(&frame).await;
    owner.id
}

async fn stop_all(owner: &mut Client, project: &str) -> u32 {
    send(
        owner,
        "project.agents.stop_all",
        json!({"project_id": project}),
        Some(Uuid::now_v7()),
    )
    .await
}

async fn reply(owner: &mut Client, within: Duration) -> Value {
    tokio::time::timeout(within, async {
        loop {
            let frame = owner.read_frame().await;
            if frame["t"] == "res" {
                break frame;
            }
        }
    })
    .await
    .expect("the next reply")
}

fn held_store(core: &Core) -> Connection {
    let held = core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    held
}

async fn wait_for_refused_writes(core: &Core, attempts: usize) {
    tokio::time::timeout(BOUND, async {
        loop {
            if core
                .trace
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|event| event.stage == Stage::Core("request.store_held"))
                .count()
                >= attempts
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the project write was refused by SQLite");
}

struct Pause(Arc<Gate>);

impl Drop for Pause {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_times_out_behind_its_projects_stop_all() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (role, no, _pm) = asking(&core, &mut owner, &project, &account).await;
    let pause = Pause(core.service().pty.park_attempt_of(&role));
    let held = held_store(&core);
    let stopping = stop_all(&mut owner, &project).await;
    wait_for_refused_writes(&core, 1).await;
    let deciding = send(&mut owner, "control.approval.decide", no.clone(), None).await;
    held.execute_batch("ROLLBACK;").unwrap();
    assert!(pause.0.parks_within(BOUND), "Stop all reached the role");

    let timed_out = reply(&mut owner, BOUND + Duration::from_secs(15)).await;
    assert_eq!(timed_out["id"], deciding, "{timed_out}");
    assert_eq!(timed_out["error"]["code"], "timeout", "{timed_out}");
    assert_eq!(
        timed_out["error"]["details"],
        json!({"what": "stop", "after_ms": 15_000}),
        "{timed_out}",
    );
    assert_eq!(timed_out["error"]["admitted"], false, "{timed_out}");
    assert_eq!(timed_out["error"]["retryable"], true, "{timed_out}");
    let list = owner
        .req("control.approval.list", json!({"project_id": project}))
        .await;
    let pending = ok(&list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == no["approval_id"])
        .expect("the timed-out decision was not taken");
    assert_eq!(pending["state"], "pending", "{pending}");
    drop(pause);
    let stopped = reply(&mut owner, BOUND).await;
    assert_eq!(stopped["id"], stopping, "{stopped}");
    ok(&stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_follows_its_projects_stop_all_through_store_retries() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (started, _launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let terminal = started["terminal"]["id"].as_str().unwrap();
    let (standin, [question]) = asks(&core, terminal, ["required"]);
    let shown = format!("permission:1:{question}");
    until(&mut owner, terminal, Some(&shown)).await;

    let held = held_store(&core);
    let stopping = stop_all(&mut owner, &project).await;
    // A second refusal proves the first one has already put Stop all back in its project row.
    wait_for_refused_writes(&core, 2).await;
    let switching = send(
        &mut owner,
        "project.set_agent_mode",
        json!({"project_id": project, "mode": "single"}),
        None,
    )
    .await;
    let answering = send(
        &mut owner,
        "agent.answer",
        press(terminal, &shown, "once"),
        None,
    )
    .await;
    // Keep the writer until Stop all refuses for good. The still-running agent can then hear.
    let stopped = reply(&mut owner, BOUND).await;
    assert_eq!(stopped["id"], stopping, "{stopped}");
    assert_eq!(stopped["error"]["code"], "store_unavailable", "{stopped}");
    assert_eq!(stopped["error"]["details"]["state"], "locked", "{stopped}");
    assert_eq!(stopped["error"]["admitted"], false, "{stopped}");
    let replies = [
        reply(&mut owner, BOUND).await,
        reply(&mut owner, BOUND).await,
    ];
    let answered = replies
        .iter()
        .find(|frame| frame["id"] == answering)
        .unwrap();
    ok(answered);
    let switched = replies
        .iter()
        .find(|frame| frame["id"] == switching)
        .unwrap();
    assert_eq!(switched["error"]["code"], "store_unavailable", "{switched}");
    held.execute_batch("ROLLBACK;").unwrap();
    assert_eq!(
        *standin.taken.lock().unwrap(),
        [(question, json!({"decision": "once"}))],
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_leaves_an_approval_in_another_project_independent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let project = core.project("team");
    let other = core.project("other");
    let account = core.account(&mut owner).await;
    let (started, _launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let (_, no, _pm) = asking(&core, &mut owner, &other, &account).await;
    let role = started["role"]["id"].as_str().unwrap();
    let pause = Pause(core.service().pty.park_attempt_of(role));
    let stopping = stop_all(&mut owner, &project).await;
    assert!(pause.0.parks_within(BOUND), "Stop all reached its own role");

    let deciding = send(&mut owner, "control.approval.decide", no, None).await;
    let decided = reply(&mut owner, BOUND).await;
    assert_eq!(decided["id"], deciding, "{decided}");
    assert_eq!(ok(&decided)["approval"]["state"], "denied", "{decided}");
    drop(pause);
    let stopped = reply(&mut owner, BOUND).await;
    assert_eq!(stopped["id"], stopping, "{stopped}");
    ok(&stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_project_setting_does_not_hold_its_agents_approval() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, no, _pm) = asking(&core, &mut owner, &project, &account).await;
    let held = held_store(&core);
    let switching = send(
        &mut owner,
        "project.set_agent_mode",
        json!({"project_id": project, "mode": "single"}),
        None,
    )
    .await;
    wait_for_refused_writes(&core, 1).await;
    let deciding = send(&mut owner, "control.approval.decide", no, None).await;
    let decided = reply(&mut owner, BOUND).await;
    assert_eq!(decided["id"], deciding, "{decided}");
    assert_eq!(ok(&decided)["approval"]["state"], "denied", "{decided}");
    held.execute_batch("ROLLBACK;").unwrap();
    let switched = reply(&mut owner, BOUND).await;
    assert_eq!(switched["id"], switching, "{switched}");
    assert_eq!(
        ok(&switched)["project"]["agent_mode"],
        "single",
        "{switched}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_setting_passes_a_parked_stop_all_after_a_store_retry() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (started, _launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let role = started["role"]["id"].as_str().unwrap();
    let pause = Pause(core.service().pty.park_attempt_of(role));
    let held = held_store(&core);
    let stopping = stop_all(&mut owner, &project).await;
    // The first refusal has already queued Stop all ahead of later project requests.
    wait_for_refused_writes(&core, 2).await;
    let switching = send(
        &mut owner,
        "project.set_agent_mode",
        json!({"project_id": project, "mode": "single"}),
        None,
    )
    .await;
    held.execute_batch("ROLLBACK;").unwrap();
    assert!(pause.0.parks_within(BOUND), "Stop all reached the role");

    let switched = reply(&mut owner, BOUND).await;
    assert_eq!(switched["id"], switching, "{switched}");
    assert_eq!(
        ok(&switched)["project"]["agent_mode"],
        "single",
        "{switched}"
    );
    drop(pause);
    let stopped = reply(&mut owner, BOUND).await;
    assert_eq!(stopped["id"], stopping, "{stopped}");
    ok(&stopped);
}
