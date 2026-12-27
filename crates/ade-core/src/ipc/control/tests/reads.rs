//! What only shows stored rows is read beside the store's lock (docs/contracts/core-ipc.md 7.2).
use super::*;

const HOUR: i64 = 3_600_000;

/// The operations that read this way. Nothing has the ids, and the usage has the rows of `spends`.
fn reads() -> [(&'static str, Value); 9] {
    let nobody = Uuid::now_v7();
    [
        ("account.move.get", json!({"move_id": nobody})),
        ("role.recovery.history", json!({"role_id": nobody})),
        ("agent.usage", json!({"from": "2026-12-01T00:00:00.000Z"})),
        ("sprint.list", json!({"project_id": nobody})),
        (
            "sprint.get",
            json!({"project_id": nobody, "sprint_id": nobody}),
        ),
        ("task.events", json!({"task_id": nobody})),
        ("mail.list", json!({"project_id": nobody})),
        ("project.run.show", json!({"project_id": nobody})),
        ("dialogue.read", json!({"terminal_id": nobody})),
    ]
}

/// The owner's window, which also asks for the project's run.
async fn window(core: &Core) -> Client {
    drop(core.owner().await);
    let features = [FEATURES, &["project_run"]].concat();
    core.hello(core.owner_pid, None, &features).await.0
}

/// One more hour with usage.
fn spends(db: &Connection) {
    let hour = now() / HOUR * HOUR;
    let ids = [(); 3].map(|()| Uuid::now_v7().to_string());
    db.execute(
        "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id,
           role_id, client, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
         VALUES (?1, 1, 'session', 'model', ?4, ?2, ?3, 'claude_code', 1, 0, 0, 1, 'transcript')",
        params![ids[0], ids[1], ids[2], hour],
    )
    .unwrap();
}

/// The rows have been looked at: `rows` hours of usage, and nothing under an unknown id.
#[track_caller]
fn shows(op: &str, answer: &Value, rows: usize) {
    if op == "agent.usage" {
        let buckets = ok(answer)["buckets"].as_array().unwrap();
        assert_eq!(buckets.len(), rows, "{answer}");
    } else {
        assert_eq!(answer["error"]["code"], "not_found", "{op}: {answer}");
    }
}

/// Event: a slow disk keeps a write of the core for seconds, and a person opens what is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_only_shows_rows_waits_for_no_write() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut asks = Vec::new();
    for read in reads() {
        asks.push((window(&core).await, read));
    }
    spends(&core.db());
    let (begun, has_begun) = mpsc::channel();
    let (end, ends) = mpsc::channel::<()>();
    let (store, db) = (core.service().store_handle().unwrap(), core.db());
    let write = thread::spawn(move || {
        let _held = store.lock().unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        spends(&db);
        begun.send(()).unwrap();
        let _ = ends.recv_timeout(3 * BOUND);
        db.execute_batch("ROLLBACK").unwrap();
    });
    has_begun.recv_timeout(BOUND).unwrap();

    let asked = asks.into_iter().map(|(mut client, (op, args))| {
        let answer = tokio::spawn(async move { client.req(op, args).await });
        (op, answer)
    });
    let (mut answers, mut late) = (Vec::new(), Vec::new());
    for (op, answer) in asked.collect::<Vec<_>>() {
        match answer.await {
            Ok(answer) => answers.push((op, answer)),
            Err(_) => late.push(op),
        }
    }
    end.send(()).unwrap();
    write.join().unwrap();
    assert_eq!(late, [] as [&str; 0], "these wait for the write");
    for (op, answer) in answers {
        shows(op, &answer, 1);
    }
}

/// Event: something changes after the rows are read and before the answer goes out. The window must
/// not take the answer for one that has the change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_has_the_number_of_the_last_event_before_its_rows() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut again = window(&core).await;
    for (rows, (op, args)) in reads().into_iter().enumerate() {
        let mut person = window(&core).await;
        let service = core.service();
        let gate = service.pty.park_read();
        let asked = args.clone();
        let answer = tokio::spawn(async move { person.req(op, asked).await });
        let parked = gate.parks_within(BOUND);
        let known = service.hub.head();
        spends(&core.db());
        let trust = !service.skip_folder_trust();
        let changed = service.set_folder_trust(trust).is_ok();
        let head = service.hub.head();
        gate.open();
        let answer = answer.await.unwrap();
        assert!(parked, "{op} was not read beside the lock");
        assert!(changed && head > known, "{op}: no event came");
        shows(op, &answer, rows);
        let ev = answer["ev"].as_u64().unwrap();
        assert!(
            ev <= known,
            "{op}: the answer names event {ev}, and its rows are from {known}"
        );
        let next = again.req(op, args).await;
        shows(op, &next, rows + 1);
        assert!(next["ev"].as_u64().unwrap() >= head, "{next}");
    }
}

/// An open view would keep SQLite from emptying the WAL file, which then grows without end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_view_is_left_open_after_an_answer() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = window(&core).await;
    for (op, args) in reads() {
        shows(op, &owner.req(op, args).await, 0);
    }
    let store = core.service().store_handle().unwrap();
    let held = store.lock().unwrap();
    let db = core.db();
    spends(&db);
    db.busy_timeout(Duration::from_secs(1)).unwrap();
    let busy: i64 = db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .unwrap();
    let state = core.service().platform.paths.dirs().state.clone();
    let left = fs::metadata(state.join("ade.sqlite3-wal")).unwrap().len();
    drop(held);
    assert_eq!((busy, left), (0, 0), "a view of a read is still open");
}
