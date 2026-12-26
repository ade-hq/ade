//! An answer from the page beside a store that another program holds (core-ipc.md 2.9).
use rusqlite::Connection;
use uuid::Uuid;

use super::{super::*, *};

/// Event: a person stops an agent, and the database is held just then. They answer its question
/// after that: the agent they have stopped must not go on with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_does_not_overtake_the_stop_of_its_agent() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (tab, _launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let terminal = tab["terminal"]["id"].as_str().unwrap();
    let wanted = [FEATURES, &[FEATURE]].concat();
    let (mut window, _) = core.hello(core.owner_pid, None, &wanted).await;
    let (standin, [request]) = asks(&core, terminal, ["required"]);
    let shown = format!("permission:1:{request}");
    until(&mut window, terminal, Some(&shown)).await;

    let state = core.service().platform.paths.dirs().state.clone();
    let held: Connection = hold_store(&state.join("ade.sqlite3"), WRITING);
    let first = window.id + 1;
    window
        .send(&json!({
            "t": "req", "id": first, "op": "agent.stop", "op_id": Uuid::now_v7(),
            "args": stop(&tab),
        }))
        .await;
    window
        .send(&json!({
            "t": "req", "id": first + 1, "op": "agent.answer",
            "args": press(terminal, &shown, "once"),
        }))
        .await;
    // The core has refused the stop once, and the answer has had all this time to go ahead.
    tokio::time::sleep(Duration::from_millis(400)).await;
    held.execute_batch("ROLLBACK;").unwrap();

    let stopped = window.read().await;
    assert_eq!(stopped["id"], first, "{stopped}");
    ok(&stopped);
    let answered = window.read().await;
    assert_eq!(answered["id"], first + 1);
    assert_eq!(answered["ok"], false, "{answered}");
    assert!(standin.taken.lock().unwrap().is_empty());
}
