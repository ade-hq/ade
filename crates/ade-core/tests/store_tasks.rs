#[path = "fixtures/task_board_v15.rs"]
mod task_board_v15;
#[path = "fixtures/task_store.rs"]
mod task_store;

use std::path::Path;

use ade_core::store::Store;
use ade_platform::fake::{self, FakeConfig};
use rusqlite::{Connection, ErrorCode, params, types::Value};

#[test]
fn populated_v9_migrates_without_changing_existing_entities() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let database = paths.dirs().state.join("ade.sqlite3");

    let before = Connection::open(&database).unwrap();
    task_store::legacy_schema(&before, 9);
    before
        .execute_batch(include_str!("fixtures/tasks-v9.sql"))
        .unwrap();
    let tables: Vec<String> = before
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         AND name <> 'backups' ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let records: Vec<_> = tables
        .iter()
        .map(|table| {
            let columns: Vec<String> = before
                .prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
                .unwrap()
                .query_map([table], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            let quoted = columns
                .iter()
                .map(|column| format!("\"{column}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let query = format!("SELECT {quoted} FROM \"{table}\" ORDER BY rowid");
            let values = rows(&before, &query);
            (table, query, values)
        })
        .collect();
    assert!(
        records
            .iter()
            .filter(|(_, _, rows)| !rows.is_empty())
            .count()
            >= 14
    );
    drop(before);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(paths, &guard).unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(54));
    let backup = Connection::open(Path::new(&status.last_backup.unwrap())).unwrap();
    let after = Connection::open(&database).unwrap();
    for (table, query, expected) in records {
        assert_eq!(rows(&after, &query), expected, "{table} after migration");
        assert_eq!(rows(&backup, &query), expected, "{table} in the backup");
    }
    let defaults: (Option<String>, i64) = after
        .query_row(
            "SELECT task_policy, task_next FROM projects WHERE id = 'p'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(defaults, (None, 1));
    for table in ["tasks", "task_events", "messages", "task_assignments"] {
        assert_eq!(
            rows(&after, &format!("SELECT * FROM {table}")),
            Vec::<Vec<Value>>::new()
        );
    }
    assert!(rows(&after, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(
        rows(
            &after,
            "SELECT from_version, to_version FROM backups ORDER BY from_version"
        ),
        vec![
            vec![Value::Integer(9), Value::Integer(10)],
            vec![Value::Integer(10), Value::Integer(11)],
            vec![Value::Integer(11), Value::Integer(12)],
            vec![Value::Integer(12), Value::Integer(13)],
            vec![Value::Integer(13), Value::Integer(14)],
            vec![Value::Integer(14), Value::Integer(15)],
            vec![Value::Integer(15), Value::Integer(16)],
            vec![Value::Integer(16), Value::Integer(17)],
            vec![Value::Integer(17), Value::Integer(18)],
            vec![Value::Integer(18), Value::Integer(19)],
            vec![Value::Integer(19), Value::Integer(20)],
            vec![Value::Integer(20), Value::Integer(21)],
            vec![Value::Integer(21), Value::Integer(22)],
            vec![Value::Integer(22), Value::Integer(23)],
            vec![Value::Integer(23), Value::Integer(24)],
            vec![Value::Integer(24), Value::Integer(25)],
            vec![Value::Integer(25), Value::Integer(26)],
            vec![Value::Integer(26), Value::Integer(27)],
            vec![Value::Integer(27), Value::Integer(28)],
            vec![Value::Integer(28), Value::Integer(29)],
            vec![Value::Integer(29), Value::Integer(30)],
            vec![Value::Integer(30), Value::Integer(31)],
            vec![Value::Integer(31), Value::Integer(32)],
            vec![Value::Integer(32), Value::Integer(33)],
            vec![Value::Integer(33), Value::Integer(34)],
            vec![Value::Integer(34), Value::Integer(35)],
            vec![Value::Integer(35), Value::Integer(36)],
            vec![Value::Integer(36), Value::Integer(37)],
            vec![Value::Integer(37), Value::Integer(38)],
            vec![Value::Integer(38), Value::Integer(39)],
            vec![Value::Integer(39), Value::Integer(40)],
            vec![Value::Integer(40), Value::Integer(41)],
            vec![Value::Integer(41), Value::Integer(42)],
            vec![Value::Integer(42), Value::Integer(43)],
            vec![Value::Integer(43), Value::Integer(44)],
            vec![Value::Integer(44), Value::Integer(45)],
            vec![Value::Integer(45), Value::Integer(46)],
            vec![Value::Integer(46), Value::Integer(47)],
            vec![Value::Integer(47), Value::Integer(48)],
            vec![Value::Integer(48), Value::Integer(49)],
            vec![Value::Integer(49), Value::Integer(50)],
            vec![Value::Integer(50), Value::Integer(51)],
            vec![Value::Integer(51), Value::Integer(52)],
            vec![Value::Integer(52), Value::Integer(53)],
            vec![Value::Integer(53), Value::Integer(54)],
        ]
    );
}

fn rows(connection: &Connection, query: &str) -> Vec<Vec<Value>> {
    let mut statement = connection.prepare(query).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| {
            (0..columns).map(|column| row.get(column)).collect()
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn populated_v15_keeps_tasks_execution_state_and_journal_with_a_verified_backup() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let db = paths.dirs().state.join("ade.sqlite3");
    let legacy = Connection::open(&db).unwrap();
    task_store::legacy_schema(&legacy, 15);
    task_board_v15::populate(&legacy);
    let query = "SELECT * FROM tasks ORDER BY id";
    let tasks = rows(&legacy, query);
    let unchanged = [
        "SELECT * FROM task_events ORDER BY n",
        "SELECT * FROM task_assignments ORDER BY id",
        "SELECT * FROM projects ORDER BY id",
        "SELECT * FROM sqlite_sequence ORDER BY name",
    ]
    .map(|query| (query, rows(&legacy, query)));
    drop(legacy);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(paths, &guard).unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(54));
    let current = Connection::open(db).unwrap();
    let backup_name_for = |version| -> String {
        current
            .query_row(
                "SELECT path FROM backups WHERE from_version = ?1",
                [version],
                |row| row.get(0),
            )
            .unwrap()
    };
    let backup_name = backup_name_for(15);
    let backup_path = paths.dirs().state.join("backups").join(&backup_name);
    let latest = status.last_backup.unwrap();
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let latest_name = Path::new(&latest).file_name().unwrap().to_str().unwrap();
    assert_eq!(
        rows(
            &current,
            "SELECT path, from_version, to_version FROM backups ORDER BY from_version"
        ),
        vec![
            vec![
                Value::Text(backup_name),
                Value::Integer(15),
                Value::Integer(16)
            ],
            vec![
                Value::Text(backup_name_for(16)),
                Value::Integer(16),
                Value::Integer(17)
            ],
            vec![
                Value::Text(backup_name_for(17)),
                Value::Integer(17),
                Value::Integer(18)
            ],
            vec![
                Value::Text(backup_name_for(18)),
                Value::Integer(18),
                Value::Integer(19)
            ],
            vec![
                Value::Text(backup_name_for(19)),
                Value::Integer(19),
                Value::Integer(20)
            ],
            vec![
                Value::Text(backup_name_for(20)),
                Value::Integer(20),
                Value::Integer(21)
            ],
            vec![
                Value::Text(backup_name_for(21)),
                Value::Integer(21),
                Value::Integer(22)
            ],
            vec![
                Value::Text(backup_name_for(22)),
                Value::Integer(22),
                Value::Integer(23)
            ],
            vec![
                Value::Text(backup_name_for(23)),
                Value::Integer(23),
                Value::Integer(24)
            ],
            vec![
                Value::Text(backup_name_for(24)),
                Value::Integer(24),
                Value::Integer(25)
            ],
            vec![
                Value::Text(backup_name_for(25)),
                Value::Integer(25),
                Value::Integer(26)
            ],
            vec![
                Value::Text(backup_name_for(26)),
                Value::Integer(26),
                Value::Integer(27)
            ],
            vec![
                Value::Text(backup_name_for(27)),
                Value::Integer(27),
                Value::Integer(28)
            ],
            vec![
                Value::Text(backup_name_for(28)),
                Value::Integer(28),
                Value::Integer(29)
            ],
            vec![
                Value::Text(backup_name_for(29)),
                Value::Integer(29),
                Value::Integer(30)
            ],
            vec![
                Value::Text(backup_name_for(30)),
                Value::Integer(30),
                Value::Integer(31)
            ],
            vec![
                Value::Text(backup_name_for(31)),
                Value::Integer(31),
                Value::Integer(32)
            ],
            vec![
                Value::Text(backup_name_for(32)),
                Value::Integer(32),
                Value::Integer(33)
            ],
            vec![
                Value::Text(backup_name_for(33)),
                Value::Integer(33),
                Value::Integer(34)
            ],
            vec![
                Value::Text(backup_name_for(34)),
                Value::Integer(34),
                Value::Integer(35)
            ],
            vec![
                Value::Text(backup_name_for(35)),
                Value::Integer(35),
                Value::Integer(36)
            ],
            vec![
                Value::Text(backup_name_for(36)),
                Value::Integer(36),
                Value::Integer(37)
            ],
            vec![
                Value::Text(backup_name_for(37)),
                Value::Integer(37),
                Value::Integer(38)
            ],
            vec![
                Value::Text(backup_name_for(38)),
                Value::Integer(38),
                Value::Integer(39)
            ],
            vec![
                Value::Text(backup_name_for(39)),
                Value::Integer(39),
                Value::Integer(40)
            ],
            vec![
                Value::Text(backup_name_for(40)),
                Value::Integer(40),
                Value::Integer(41)
            ],
            vec![
                Value::Text(backup_name_for(41)),
                Value::Integer(41),
                Value::Integer(42)
            ],
            vec![
                Value::Text(backup_name_for(42)),
                Value::Integer(42),
                Value::Integer(43)
            ],
            vec![
                Value::Text(backup_name_for(43)),
                Value::Integer(43),
                Value::Integer(44)
            ],
            vec![
                Value::Text(backup_name_for(44)),
                Value::Integer(44),
                Value::Integer(45)
            ],
            vec![
                Value::Text(backup_name_for(45)),
                Value::Integer(45),
                Value::Integer(46)
            ],
            vec![
                Value::Text(backup_name_for(46)),
                Value::Integer(46),
                Value::Integer(47)
            ],
            vec![
                Value::Text(backup_name_for(47)),
                Value::Integer(47),
                Value::Integer(48)
            ],
            vec![
                Value::Text(backup_name_for(48)),
                Value::Integer(48),
                Value::Integer(49)
            ],
            vec![
                Value::Text(backup_name_for(49)),
                Value::Integer(49),
                Value::Integer(50)
            ],
            vec![
                Value::Text(backup_name_for(50)),
                Value::Integer(50),
                Value::Integer(51)
            ],
            vec![
                Value::Text(backup_name_for(51)),
                Value::Integer(51),
                Value::Integer(52)
            ],
            vec![
                Value::Text(backup_name_for(52)),
                Value::Integer(52),
                Value::Integer(53)
            ],
            vec![
                Value::Text(latest_name.into()),
                Value::Integer(53),
                Value::Integer(54)
            ],
        ]
    );
    assert_eq!(
        rows(&backup, "PRAGMA user_version"),
        vec![vec![Value::Integer(15)]]
    );
    assert_eq!(
        rows(&backup, "PRAGMA integrity_check"),
        vec![vec![Value::Text("ok".into())]]
    );
    assert_eq!(rows(&backup, query), tasks);
    for (query, old) in unchanged {
        let mut now = rows(&current, query);
        if query.contains("FROM projects") {
            // v28 appends each project's terminal history, 1,000 lines (core-ipc 24.2), and v34
            // its last cleanup pass, none yet (4.4.9).
            for row in &mut now {
                assert_eq!(row.pop(), Some(Value::Null), "{query} strictness");
                assert_eq!(row.pop(), Some(Value::Null), "{query} pass");
                assert_eq!(row.pop(), Some(Value::Integer(1000)), "{query} history");
            }
        }
        if query.contains("FROM task_assignments") {
            for row in &mut now {
                assert_eq!(row.pop(), Some(Value::Null), "{query} review_slot");
                assert_eq!(row.pop(), Some(Value::Null), "{query} strictness");
            }
        }
        assert_eq!(now, old, "{query} after migration");
        assert_eq!(rows(&backup, query), old, "{query} in backup");
    }
    let mut migrated = rows(&current, query);
    for (task, status) in migrated.iter_mut().zip(["done", "backlog"]) {
        assert_eq!(task.pop(), Some(Value::Null));
        assert_eq!(task.pop(), Some(Value::Null));
        assert_eq!(task.pop(), Some(Value::Null));
        let Value::Text(board) = task.pop().unwrap() else {
            panic!("missing board JSON")
        };
        let board: serde_json::Value = serde_json::from_str(&board).unwrap();
        assert_eq!(
            board,
            serde_json::json!({
                "status":status,"position":0,"assignees":[],"labels":[],"sprint_id":null,"archived_at":null
            })
        );
    }
    assert_eq!(migrated, tasks);
    assert!(rows(&current, "PRAGMA foreign_key_check").is_empty());
}

#[test]
fn assignments_and_approvals_enforce_uniqueness_and_holder_checks() {
    let database = Connection::open_in_memory().unwrap();
    task_store::legacy_schema(&database, 9);
    database
        .execute_batch(include_str!("fixtures/tasks-v9.sql"))
        .unwrap();
    database
        .execute_batch(include_str!("../src/store/schema-v10.sql"))
        .unwrap();
    database
        .execute_batch(
            "PRAGMA foreign_keys = ON;
         INSERT INTO tasks (id, project_id, key, title, kind, state, last_step,
          created_by, created_at, opened_at, updated_at)
          VALUES ('a', 'p', 'SHOP-1', 'A', 'routine', 'open', 'pm', '{}', 1, 1, 1),
                 ('b', 'p', 'SHOP-2', 'B', 'routine', 'open', 'pm', '{}', 1, 1, 1),
                 ('c', 'p', 'SHOP-3', 'C', 'routine', 'open', 'pm', '{}', 1, 1, 1);
         INSERT INTO merge_receipts VALUES ('m1', 'p', 'approved', '{}', 1),
                                           ('m2', 'p', 'approved', '{}', 2),
                                           ('m0', 'p', 'merged', '{}', 0);",
        )
        .unwrap();
    let assignment = |id: &str,
                      task: &str,
                      parent: Option<&str>,
                      role: Option<&str>,
                      session: Option<&str>,
                      purpose: &str,
                      ended: Option<i64>| {
        database.execute(
            "INSERT INTO task_assignments (id, task_id, parent_id, role_id, session, purpose,
              attempt, by_actor, started_at, ended_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, '{}', 1, ?7)",
            params![id, task, parent, role, session, purpose, ended],
        )
    };
    assignment("top", "a", None, Some("lead"), None, "plan", None).unwrap();
    constraint(
        assignment("top2", "a", None, None, Some("lead"), "lead", None),
        "task_assignments.task_id",
    );
    assignment("old-top", "a", None, None, Some("lead"), "lead", Some(2)).unwrap();
    assignment("next", "a", Some("top"), Some("worker"), None, "work", None).unwrap();
    constraint(
        assignment("next2", "a", Some("top"), None, Some("lead"), "lead", None),
        "task_assignments.parent_id",
    );
    assignment(
        "old-next",
        "a",
        Some("top"),
        None,
        Some("lead"),
        "lead",
        Some(2),
    )
    .unwrap();
    constraint(
        assignment("busy", "b", None, Some("worker"), None, "review", None),
        "task_assignments.role_id",
    );
    assignment("old-work", "b", None, Some("worker"), None, "work", Some(2)).unwrap();
    assignment("also-plans", "b", None, Some("worker"), None, "plan", None).unwrap();

    constraint(
        assignment("missing", "c", None, None, None, "plan", None),
        "(role_id IS NULL) <> (session IS NULL)",
    );
    constraint(
        assignment("both", "c", None, Some("lead"), Some("lead"), "plan", None),
        "(role_id IS NULL) <> (session IS NULL)",
    );
    for purpose in ["work", "review"] {
        constraint(
            assignment(purpose, "c", None, None, Some("lead"), purpose, None),
            "session IS NULL OR purpose",
        );
    }
    assignment("session", "c", None, None, Some("lead"), "lead", None).unwrap();

    let member = |receipt: &str, state: &str| {
        database.execute(
            "INSERT INTO merge_members VALUES (?1, 1, 'a', ?2, '{}')",
            params![receipt, state],
        )
    };
    member("m0", "merged").unwrap();
    member("m1", "approved").unwrap();
    constraint(member("m2", "approved"), "merge_members.task_id");
}

fn constraint(result: rusqlite::Result<usize>, expected: &str) {
    let error = result.unwrap_err();
    assert_eq!(
        error.sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    assert!(error.to_string().contains(expected), "{error}");
}

#[test]
fn sqlite_refuses_a_second_active_sprint_in_the_same_project() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let db = paths.dirs().state.join("ade.sqlite3");
    let before = Connection::open(&db).unwrap();
    task_store::legacy_schema(&before, 9);
    before
        .execute_batch(include_str!("fixtures/tasks-v9.sql"))
        .unwrap();
    drop(before);
    let guard = platform.lifetime.acquire_instance().unwrap();
    let _store = Store::open(paths, &guard).unwrap();
    let database = Connection::open(db).unwrap();
    database
        .execute_batch(
            "PRAGMA foreign_keys = ON;
         INSERT INTO sprints (id, project_id, record) VALUES
         ('first', 'p', '{\"state\":\"active\"}'), ('second', 'p', '{\"state\":\"planned\"}');",
        )
        .unwrap();
    let promote = || {
        database.execute(
            "UPDATE sprints SET record = json_set(record, '$.state', 'active') WHERE id = 'second'",
            [],
        )
    };
    constraint(promote(), "sprints.project_id");
    database.execute(
        "UPDATE sprints SET record = json_set(record, '$.state', 'completed') WHERE id = 'first'",
        [],
    ).unwrap();
    assert_eq!(promote().unwrap(), 1);
}

#[test]
fn populated_v11_keeps_all_rows_including_usage_and_task_history() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let database = paths.dirs().state.join("ade.sqlite3");
    let before = Connection::open(&database).unwrap();
    task_store::legacy_schema(&before, 9);
    before
        .execute_batch(include_str!("fixtures/tasks-v9.sql"))
        .unwrap();
    before
        .execute_batch(include_str!("../src/store/schema-v10.sql"))
        .unwrap();
    before
        .execute_batch(include_str!("../src/store/schema-v11.sql"))
        .unwrap();
    before.execute_batch(
        "PRAGMA user_version = 11;
         UPDATE window_close SET behavior='stop' WHERE singleton=1;
         INSERT INTO window_restore_limits (terminal_id,generation,resets_at)
         VALUES ('t',1,'2026-12-13T07:00:00.000Z');
         INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,created_at,opened_at,updated_at)
         VALUES ('task','p','SHOP-1','Keep history','implementation','open','worker','{}',3,3,4);
         INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
         VALUES ('assignment','task','worker','work',1,'{}',3);
         INSERT INTO assignment_generations VALUES ('assignment','t',1,'codex','model','[]',3,NULL);
         INSERT INTO task_events (task_id,project_id,kind,by_actor,at)
         VALUES ('task','p','created','{}',3);
         INSERT INTO task_usage VALUES ('assignment','t',1,'model',1,2,3,4);",
    ).unwrap();
    let tables = rows(
        &before,
        "SELECT name FROM sqlite_schema WHERE type = 'table'
        AND name NOT LIKE 'sqlite_%' ORDER BY name",
    );
    let snapshots: Vec<_> = tables
        .into_iter()
        .map(|row| {
            let Value::Text(table) = &row[0] else {
                panic!("expected table name")
            };
            let mut statement = before
                .prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
                .unwrap();
            let columns = statement
                .query_map([table], |row| row.get::<_, String>(0))
                .unwrap()
                .map(|column| format!("\"{}\"", column.unwrap()))
                .collect::<Vec<_>>()
                .join(",");
            let query = format!("SELECT {columns} FROM \"{table}\" ORDER BY rowid");
            let snapshot = rows(&before, &query);
            (table.clone(), query, snapshot)
        })
        .collect();
    drop(before);

    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(paths, &guard).unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(54));
    let after = Connection::open(database).unwrap();
    let v11_backup: String = after
        .query_row(
            "SELECT path FROM backups WHERE from_version = 11",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let backup = Connection::open(paths.dirs().state.join("backups").join(v11_backup)).unwrap();
    for (table, query, expected) in snapshots {
        assert_eq!(rows(&backup, &query), expected, "{table} in the v11 backup");
        if table != "backups" {
            assert_eq!(rows(&after, &query), expected, "{table} after v17");
        }
    }
    assert_eq!(
        rows(
            &after,
            "SELECT from_version,to_version FROM backups ORDER BY from_version"
        ),
        vec![
            vec![Value::Integer(11), Value::Integer(12)],
            vec![Value::Integer(12), Value::Integer(13)],
            vec![Value::Integer(13), Value::Integer(14)],
            vec![Value::Integer(14), Value::Integer(15)],
            vec![Value::Integer(15), Value::Integer(16)],
            vec![Value::Integer(16), Value::Integer(17)],
            vec![Value::Integer(17), Value::Integer(18)],
            vec![Value::Integer(18), Value::Integer(19)],
            vec![Value::Integer(19), Value::Integer(20)],
            vec![Value::Integer(20), Value::Integer(21)],
            vec![Value::Integer(21), Value::Integer(22)],
            vec![Value::Integer(22), Value::Integer(23)],
            vec![Value::Integer(23), Value::Integer(24)],
            vec![Value::Integer(24), Value::Integer(25)],
            vec![Value::Integer(25), Value::Integer(26)],
            vec![Value::Integer(26), Value::Integer(27)],
            vec![Value::Integer(27), Value::Integer(28)],
            vec![Value::Integer(28), Value::Integer(29)],
            vec![Value::Integer(29), Value::Integer(30)],
            vec![Value::Integer(30), Value::Integer(31)],
            vec![Value::Integer(31), Value::Integer(32)],
            vec![Value::Integer(32), Value::Integer(33)],
            vec![Value::Integer(33), Value::Integer(34)],
            vec![Value::Integer(34), Value::Integer(35)],
            vec![Value::Integer(35), Value::Integer(36)],
            vec![Value::Integer(36), Value::Integer(37)],
            vec![Value::Integer(37), Value::Integer(38)],
            vec![Value::Integer(38), Value::Integer(39)],
            vec![Value::Integer(39), Value::Integer(40)],
            vec![Value::Integer(40), Value::Integer(41)],
            vec![Value::Integer(41), Value::Integer(42)],
            vec![Value::Integer(42), Value::Integer(43)],
            vec![Value::Integer(43), Value::Integer(44)],
            vec![Value::Integer(44), Value::Integer(45)],
            vec![Value::Integer(45), Value::Integer(46)],
            vec![Value::Integer(46), Value::Integer(47)],
            vec![Value::Integer(47), Value::Integer(48)],
            vec![Value::Integer(48), Value::Integer(49)],
            vec![Value::Integer(49), Value::Integer(50)],
            vec![Value::Integer(50), Value::Integer(51)],
            vec![Value::Integer(51), Value::Integer(52)],
            vec![Value::Integer(52), Value::Integer(53)],
            vec![Value::Integer(53), Value::Integer(54)],
        ]
    );
    assert!(rows(&after, "PRAGMA foreign_key_check").is_empty());
}
