//! Event tests through the status-only wiring (`terminal_changed` / `flush`)
//! with an injectable clock, plus a real-time check that a deferred event is
//! released by its own one-shot timer (tasks.md 7.4, review B1/B2/B4).

use std::{
    net::Ipv4Addr,
    sync::{Arc, mpsc::sync_channel},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use ade_platform::{
    CoreLifetime,
    fake::{self, FakeConfig},
};
use rusqlite::{Connection, params};
use serde_json::Value;
use uuid::Uuid;

use super::{flush_at, terminal_changed, terminal_changed_at};
use crate::{
    events::{ConnectionId, Output},
    store::{Change, ProjectRecord},
    supervisor::{Options, Service, StartError, now, run_service},
    wire::{
        agents::AdapterAgentMode,
        common::Topic,
        projects::{ProjectOrigin, ProjectState},
        session::SubscribeArgs,
    },
};

const BOUND: Duration = Duration::from_secs(10);

struct Core {
    service: Arc<Service>,
    lifetime: Arc<dyn CoreLifetime>,
    thread: Option<JoinHandle<Result<(), StartError>>>,
    _root: tempfile::TempDir,
}

impl Core {
    fn start() -> Self {
        let root = tempfile::TempDir::new().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        let (platform, machine) = fake::platform(FakeConfig::new(&canonical)).unwrap();
        let lifetime = machine.another_instance().lifetime;
        let (send, receive) = sync_channel(1);
        let thread = thread::spawn(move || {
            run_service(
                platform,
                Options::default(),
                crate::ipc::default_limits(),
                Some(vec![Ipv4Addr::LOCALHOST]),
                |service| send.send(service.clone()).unwrap(),
            )
        });
        let service = receive.recv_timeout(BOUND).unwrap();
        let deadline = Instant::now() + BOUND;
        while service.store_handle().is_none() {
            assert!(Instant::now() < deadline, "service store never opened");
            thread::sleep(Duration::from_millis(10));
        }
        Self {
            service,
            lifetime,
            thread: Some(thread),
            _root: root,
        }
    }

    fn database(&self) -> Connection {
        Connection::open(self.service.platform.paths.dirs().state.join("ade.sqlite3")).unwrap()
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.lifetime.stop(BOUND).unwrap();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap().unwrap();
        }
    }
}

/// A team project with one open task held by a worker role whose terminal runs.
/// Returns `(task, role, terminal)`.
fn seed(core: &Core) -> (String, String, String) {
    let handle = core.service.store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let db = core.database();
    let at = now();
    let paths = core.service.platform.paths.as_ref();
    let path = core._root.path().canonicalize().unwrap().join("shop");
    let git = path.join(".git");
    std::fs::create_dir_all(&git).unwrap();
    let project = Uuid::now_v7().to_string();
    let record = ProjectRecord {
        id: project.clone(),
        key: "shop".into(),
        name: "shop".into(),
        path: path.to_string_lossy().into_owned(),
        canonical_path: paths.canonicalize(&path).unwrap(),
        file_id: paths.file_id(&path).unwrap(),
        common_dir: paths.canonicalize(&git).unwrap(),
        common_dir_file_id: paths.file_id(&git).unwrap(),
        default_branch: Some("main".into()),
        state: ProjectState::Ok,
        origin: ProjectOrigin::Local,
        added_at: at,
        updated_at: at,
        removed_at: None,
    };
    store
        .apply(&[
            Change::PutProject(&record),
            Change::SetAgentMode {
                project: &project,
                mode: AdapterAgentMode::Team,
            },
        ])
        .unwrap();
    let task = Uuid::now_v7().to_string();
    db.execute(
        "INSERT INTO tasks (id, project_id, key, title, kind, body, words, state, last_step, created_by, created_at, opened_at, updated_at)
         VALUES (?1, ?2, 'ACME-1', 'Offer', 'implementation', '', '[]', 'open', 'worker', '{\"kind\":\"core\"}', ?3, ?3, ?3)",
        params![task, project, at],
    )
    .unwrap();
    let role = Uuid::now_v7().to_string();
    db.execute(
        "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at, seat)
         VALUES (?1, ?2, 'builder', 'Builder', 'codex', 'running', ?3, ?3, 'worker')",
        params![role, project, at],
    )
    .unwrap();
    let terminal = Uuid::now_v7().to_string();
    db.execute(
        "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args, env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
         SELECT ?1, id, path, canonical_path, 'fake', '[]', '[]', 100, 30, 'running', 1, 1, ?2, ?2, ?3 FROM projects WHERE id = ?4",
        params![terminal, at, role, project],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_assignments (id, task_id, role_id, session, purpose, attempt, by_actor, started_at)
         VALUES (?1, ?2, ?3, NULL, 'work', 1, '{\"kind\":\"core\"}', ?4)",
        params![Uuid::now_v7().to_string(), task, role, at],
    )
    .unwrap();
    (task, role, terminal)
}

fn subscribe_tasks(core: &Core) -> ConnectionId {
    let hub = &core.service.hub;
    let (conn, _notify) = hub.attach();
    hub.enable_tasks(conn);
    hub.subscribe(
        conn,
        1,
        SubscribeArgs {
            topics: vec![Topic::Tasks],
            project_id: None,
            cursor: None,
            snapshot: None,
        },
        None,
    )
    .unwrap();
    // Drain the subscribe response (and any replay) before counting.
    while let Some(output) = hub.next(conn) {
        if matches!(output, Output::Response { .. }) {
            break;
        }
    }
    conn
}

fn task_events(core: &Core, conn: ConnectionId) -> Vec<Value> {
    let mut events = Vec::new();
    while let Some(output) = core.service.hub.next(conn) {
        if let Output::Event { text, .. } = output {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["name"] == "task.updated" {
                events.push(value);
            }
        }
    }
    events
}

fn set_role_state(core: &Core, role: &str, state: &str) {
    core.database()
        .execute(
            "UPDATE roles SET state = ?2 WHERE id = ?1",
            params![role, state],
        )
        .unwrap();
}

/// A flap of the agent's state within one second gives one event (the leading
/// edge) plus the trailing one once the second passes. Driven by a test clock.
#[test]
fn flap_within_one_second_gives_one_event_plus_trailing() {
    let core = Core::start();
    let (task, role, terminal) = seed(&core);
    let conn = subscribe_tasks(&core);
    let handle = core.service.store_handle().unwrap();
    let store = handle.lock().unwrap();
    let row = store.terminal(&terminal).unwrap().unwrap();
    let clock = 100_000;

    // Working: the leading edge emits at once, with a null journal row.
    assert!(terminal_changed_at(&core.service, &store, &row, clock).is_empty());
    let events = task_events(&core, conn);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["data"]["task"]["status"], "working");
    assert_eq!(events[0]["data"]["event"], Value::Null);

    // Idle within the second: deferred, and a one-shot release is requested.
    set_role_state(&core, &role, "waiting_input");
    let timers = terminal_changed_at(&core.service, &store, &row, clock + 200);
    assert_eq!(timers.len(), 1);
    assert_eq!(timers[0].0, task);
    assert_eq!(timers[0].1, clock + super::coalescer::COALESCE_MS);

    // Flap back and forth inside the same second: still no further event.
    set_role_state(&core, &role, "running");
    assert!(terminal_changed_at(&core.service, &store, &row, clock + 400).is_empty());
    set_role_state(&core, &role, "waiting_input");
    assert!(terminal_changed_at(&core.service, &store, &row, clock + 600).is_empty());
    assert!(task_events(&core, conn).is_empty());

    // The trailing event is released once the second has passed.
    flush_at(&core.service, &store, clock + super::coalescer::COALESCE_MS);
    let events = task_events(&core, conn);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["data"]["task"]["status"], "waiting");
    assert_eq!(events[0]["data"]["event"], Value::Null);
}

/// A repeated state (a title or attach publish) does not emit again.
#[test]
fn unchanged_state_emits_nothing() {
    let core = Core::start();
    let (_task, _role, terminal) = seed(&core);
    let conn = subscribe_tasks(&core);
    let handle = core.service.store_handle().unwrap();
    let store = handle.lock().unwrap();
    let row = store.terminal(&terminal).unwrap().unwrap();
    let clock = 100_000;
    assert!(terminal_changed_at(&core.service, &store, &row, clock).is_empty());
    assert_eq!(task_events(&core, conn).len(), 1);
    // Same working state a moment later: no change, no event.
    assert!(terminal_changed_at(&core.service, &store, &row, clock + 300).is_empty());
    assert!(task_events(&core, conn).is_empty());
}

/// A deferred event is released by its own one-shot timer even when no other
/// terminal runs (review B2). Real time, since the timer sleeps on the runtime.
#[test]
fn deferred_event_is_released_by_its_own_timer() {
    let core = Core::start();
    let (_task, role, terminal) = seed(&core);
    let conn = subscribe_tasks(&core);
    let handle = core.service.store_handle().unwrap();
    let row = {
        let store = handle.lock().unwrap();
        store.terminal(&terminal).unwrap().unwrap()
    };
    // Leading edge (working).
    {
        let store = handle.lock().unwrap();
        terminal_changed(&core.service, &store, &row);
    }
    assert_eq!(task_events(&core, conn).len(), 1);
    // Idle: deferred; terminal_changed schedules the one-shot release.
    {
        let store = handle.lock().unwrap();
        set_role_state(&core, &role, "waiting_input");
        terminal_changed(&core.service, &store, &row);
    }
    assert!(task_events(&core, conn).is_empty());
    // The timer releases the trailing event without any other terminal's loop.
    let deadline = Instant::now() + Duration::from_secs(4);
    let events = loop {
        let events = task_events(&core, conn);
        if !events.is_empty() || Instant::now() >= deadline {
            break events;
        }
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(
        events.len(),
        1,
        "the one-shot timer releases the trailing event"
    );
    assert_eq!(events[0]["data"]["task"]["status"], "waiting");
    assert_eq!(events[0]["data"]["event"], Value::Null);
}
