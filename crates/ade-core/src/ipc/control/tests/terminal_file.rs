//! Who may ask where a printed file is, and what the answer rests on (core-ipc.md 4.5.14). The
//! search itself is in `pty/file.rs`; `matrix.rs` refuses the operation to every set.

use std::fs;

use rusqlite::params;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Core, FEATURES, FakeContainment, ok};
use crate::{
    ipc::{Features, owner_principal, welcome_with},
    wire::common::{AuthScheme, Principal, PrincipalKind},
};

const OP: &str = "terminal.file";
const FEATURE: &str = "terminal_files";

/// A terminal that ended in a folder. Its text stays on the screen, and so do its files.
fn terminal(core: &Core, project: Option<&str>, folder: &str) -> String {
    let id = Uuid::now_v7().to_string();
    let path = core.root.path().canonicalize().unwrap().join(folder);
    let service = core.service();
    let canonical = service.platform.paths.canonicalize(&path).unwrap();
    core.db()
        .execute(
            "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
                 env_names, cols, rows, state, generation, position, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 'fake', '[]', '[]', 100, 30, 'exited', 1, 1, 1, 1)",
            params![id, project, canonical.as_str()],
        )
        .unwrap();
    id
}

fn worktree(core: &Core, project: &str, folder: &str, state: &str) {
    let path = core.root.path().canonicalize().unwrap().join(folder);
    let service = core.service();
    let canonical = service.platform.paths.canonicalize(&path).unwrap();
    core.db()
        .execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, state,
                 created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 'sibling', 'ade', ?4, 1, 1)",
            params![
                Uuid::now_v7().to_string(),
                project,
                canonical.as_str(),
                state
            ],
        )
        .unwrap();
}

fn write(core: &Core, name: &str) -> Value {
    let path = core.root.path().canonicalize().unwrap().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "first\n").unwrap();
    let service = core.service();
    json!(service.platform.paths.canonicalize(&path).unwrap().as_str())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_finds_a_printed_file_in_the_folders_of_the_project_only() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    let project = core.project("team");
    let app = write(&core, "team/src/app.ts");
    let task = write(&core, "team-task/src/app.ts");
    let foreign = write(&core, "other/src/app.ts");
    let stale = write(&core, "team-gone/src/app.ts");
    worktree(&core, &project, "team-task", "ready");
    worktree(&core, &project, "team-gone", "removing");
    let main = terminal(&core, Some(&project), "team");
    let own = terminal(&core, Some(&project), "team-task");
    let free = terminal(&core, None, "team");

    let wanted = [FEATURES, &[FEATURE]].concat();
    let (mut window, welcome) = core.hello(core.owner_pid, None, &wanted).await;
    let features = welcome["features"].as_array().unwrap();
    assert!(features.contains(&json!(FEATURE)), "{welcome}");
    for (terminal, named, found) in [
        (&main, json!("src/app.ts"), &app),
        (&own, json!("src/app.ts"), &task),
        (&main, task.clone(), &task),
        (&main, json!("src/gone.ts"), &Value::Null),
        (&main, foreign, &Value::Null),
        (&main, stale, &Value::Null),
        // A terminal of no project has no folders to look in.
        (&free, app.clone(), &Value::Null),
    ] {
        let args = json!({"terminal_id": terminal, "path": named});
        let answer = window.req(OP, args.clone()).await;
        assert_eq!(ok(&answer)["file"], *found, "{args}");
    }

    let unknown = json!({"terminal_id": Uuid::now_v7(), "path": "src/app.ts"});
    let answer = window.req(OP, unknown).await;
    assert_eq!(answer["error"]["code"], "not_found", "{answer}");
    core.db()
        .execute(
            "UPDATE projects SET removed_at = 1 WHERE id = ?1",
            [&project],
        )
        .unwrap();
    let args = json!({"terminal_id": main, "path": "src/app.ts"});
    let answer = window.req(OP, args).await;
    assert_eq!(ok(&answer)["file"], Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_printed_file_is_looked_up_for_the_window_alone() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut older = core.owner().await;
    let args = json!({"terminal_id": Uuid::now_v7(), "path": "src/app.ts"});
    let refused = older.req(OP, args).await;
    assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");

    let owner = owner_principal(AuthScheme::Peer);
    for (kind, expected) in [
        (PrincipalKind::Owner, true),
        (PrincipalKind::Phone, false),
        (PrincipalKind::Role, false),
        (PrincipalKind::Cli, false),
    ] {
        let principal = Principal {
            kind,
            ..owner.clone()
        };
        let features = Features::requested(&[FEATURE.to_owned()]);
        let welcome = welcome_with(&core.service(), &principal, features);
        let offered = welcome.features.contains(&FEATURE.to_owned());
        assert_eq!(offered, expected, "{kind:?}");
    }
}
