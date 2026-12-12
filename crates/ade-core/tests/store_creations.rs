//! The v6 to v7 migration of the store (core IPC 15.4): the mode column stays what it was.

use ade_core::store::Store;
use ade_core::wire::agents::AdapterAgentMode;
use ade_platform::fake::{self, FakeConfig};
use rusqlite::Connection;

const PROJECT_COLUMNS: &str = "id, key, name, path, canonical_path, file_id, common_dir,
    common_dir_file_id, default_branch, state, added_at, updated_at, origin, agent_mode";

#[test]
fn migrating_a_populated_v6_store_keeps_every_projects_mode() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let database = paths.dirs().state.join("ade.sqlite3");

    // A current store, taken back to what a v6 core wrote.
    {
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(paths, &guard).unwrap());
    }
    {
        let connection = Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER control_project_removed;
                 DROP TRIGGER control_account_changed;
                 DROP TABLE control_sessions;
                 DROP TABLE control_overage;
                 ALTER TABLE roles DROP COLUMN seat;
                 ALTER TABLE roles DROP COLUMN started_by;
                 ALTER TABLE roles DROP COLUMN keep;
                 DROP TABLE role_handovers;
                 DROP TABLE project_creations;
                 ALTER TABLE roles DROP COLUMN first_prompt;
                 ALTER TABLE roles DROP COLUMN standing;
                 PRAGMA user_version = 6;",
            )
            .unwrap();
        for (id, key, origin, mode) in [
            // A v6 row of the sandbox project: its mode came from its origin, not from the column.
            ("sandbox", "ade-sandbox", r#"{"kind":"sandbox"}"#, "single"),
            ("local", "local", r#"{"kind":"local"}"#, "single"),
            ("other", "other", r#"{"kind":"local"}"#, "single"),
        ] {
            connection
                .execute(
                    &format!(
                        "INSERT INTO projects ({PROJECT_COLUMNS})
                         VALUES (?1, ?2, ?2, '/p/' || ?2, '/p/' || ?2, '1:' || ?2, '/p/' || ?2 || '/.git',
                                 '2:' || ?2, 'main', 'ok', 1, 1, ?3, ?4)"
                    ),
                    rusqlite::params![id, key, origin, mode],
                )
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
                 VALUES ('role', 'sandbox', 'pm', 'pm', 'claude_code', 'never_started', 1, 1)",
                [],
            )
            .unwrap();
    }

    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(paths, &guard).unwrap();
    assert_eq!(store.status().unwrap().schema_version, Some(9));
    assert_eq!(
        store.agent_mode("sandbox").unwrap(),
        Some(AdapterAgentMode::Team)
    );
    for project in ["local", "other"] {
        assert_eq!(
            store.agent_mode(project).unwrap(),
            Some(AdapterAgentMode::Single)
        );
    }
    assert_eq!(store.agent_mode("absent").unwrap(), None);
    // The new tables and columns are there and empty; the existing role has no first prompt.
    assert!(store.open_creations().unwrap().is_empty());
    assert_eq!(store.first_prompt("role").unwrap(), None);
    let connection = Connection::open(&database).unwrap();
    let standing: Option<String> = connection
        .query_row("SELECT standing FROM roles WHERE id = 'role'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(standing, None);
    let backups: i64 = connection
        .query_row(
            "SELECT count(*) FROM backups WHERE from_version = 6 AND to_version = 7",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(backups, 1);
}
