//! CT-1 upgrades the previous store while preserving each role's identity.

#[path = "fixtures/task_store.rs"]
mod task_store;

use ade_core::store::Store;
use ade_platform::fake::{self, FakeConfig};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

#[test]
fn migrating_v8_assigns_owner_sets_and_keeps_the_v8_backup() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
    let paths = platform.paths.as_ref();
    let guard = platform.lifetime.acquire_instance().unwrap();
    paths.ensure_private_dir(&paths.dirs().state).unwrap();
    let database = paths.dirs().state.join("ade.sqlite3");
    let db = Connection::open(&database).unwrap();
    task_store::legacy_schema(&db, 8);
    db.execute_batch(
        "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
         VALUES ('project','project','Project','/fixture','/fixture','1:2','/fixture/.git','1:3','ok',1,1);",
    ).unwrap();
    for key in ["pm", "lead", "agent", "design"] {
        db.execute(
            "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
             VALUES (?1,'project',?1,?1,'claude_code','never_started',1,1)",
            [key],
        )
        .unwrap();
    }
    drop(db);

    let store = Store::open(paths, &guard).unwrap();
    let status = store.status().unwrap();
    assert_eq!(status.schema_version, Some(34));
    let db = Connection::open(&database).unwrap();
    let v8_backup: String = db
        .query_row(
            "SELECT path FROM backups WHERE from_version = 8 AND to_version = 9",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let backup =
        Connection::open(database.parent().unwrap().join("backups").join(v8_backup)).unwrap();
    let version: i64 = backup
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 8);
    assert!(backup.prepare("SELECT seat FROM roles").is_err());

    for (key, expected_set) in [
        ("pm", "pm"),
        ("lead", "lead"),
        ("agent", "agent"),
        ("design", "worker"),
    ] {
        let (id, seat, started_by, keep): (String, String, String, Option<String>) = db
            .query_row(
                "SELECT id, seat, started_by, keep FROM roles WHERE key = ?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(id, key);
        assert_eq!(seat, expected_set);
        assert_eq!(
            serde_json::from_str::<Value>(&started_by).unwrap(),
            json!({"kind":"owner"})
        );
        assert!(keep.is_none());
        assert_eq!(
            db.query_row(
                "SELECT sandbox, sandbox_by FROM roles WHERE key = ?1",
                [key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            )
            .unwrap(),
            ("off".into(), None),
        );
    }
    assert_eq!(
        db.query_row(
            "SELECT from_version, to_version FROM backups WHERE from_version = 9",
            params![],
            |row| { Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)) }
        )
        .unwrap(),
        (9, 10)
    );
}
