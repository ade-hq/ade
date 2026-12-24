//! A stopped role's session is free only when its last generation is proved gone.

use ade_platform::fake::{self, FakeConfig};
use rusqlite::Connection;

use super::*;
use crate::agents::opencode::monitor;

const SESSION: &str = "ses_fixture";

/// A new OpenCode launch, which learns its session only from its own server.
fn launch(root: &std::path::Path) -> LaunchPlan {
    let account = LaunchAccount {
        account_id: "account-1".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program: root.join(AccountClient::OpenCode2.program()),
        home: Some(root.join("opencode")),
        client_version: Some("2.4.1".into()),
    };
    let mut env = Environment::new();
    env.set("HOME", root);
    let request = LaunchRequest {
        terminal_id: "terminal-1",
        role_id: "role-1",
        generation: 1,
        cwd: root,
        owner_home: root,
        account: &account,
        resume: None,
        model: None,
        effort: None,
        prompt: None,
        title: "Agent",
        forwarder: &root.join("ade-core"),
        generation_dir: &root.join("generation"),
    };
    AccountClient::OpenCode2
        .definition()
        .adapter
        .launch(request, env, 0)
        .unwrap()
}

#[test]
fn the_first_opencode_generation_holds_its_session_until_its_end_is_proved() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("opencode")).unwrap();
    let (platform, _machine) = fake::platform(FakeConfig::new(&root)).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    // Rows the real flow reaches through projects and launches.
    let database = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    database
        .execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
               VALUES ('role-1', 'project-1', 'worker', 'Worker', 'open_code2', 'never_started', 0, 0);
             INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
               env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
               VALUES ('terminal-1', 'project-1', '/', '/', 'sh', '[]', '[]', 80, 24, 'running', 1,
                 0, 0, 0, 'role-1');
             INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
               core_instance, started_at)
               VALUES ('terminal-1', 1, 'running', 'boot', 'cgroup', '/', 'core', 0);",
        )
        .unwrap();
    store.put_claude_plan("terminal-1", &launch(&root)).unwrap();
    let mut generation = store.claude_generation("terminal-1", 1).unwrap().unwrap();
    assert!(generation.binding.session.id.is_none());
    monitor::confirm(SESSION, &mut generation);
    generation.end(1000);
    store.save_claude("terminal-1", &generation).unwrap();

    let role = store.role("role-1").unwrap().unwrap();
    let row = terminal(&store, "terminal-1").unwrap();
    let session = role.session.clone().unwrap();
    assert_eq!(session.id.as_deref(), Some(SESSION));
    assert!(session.resumable);
    for (survivors, refusal) in [("possible", Some("lease_held")), ("none", None)] {
        database
            .execute(
                "UPDATE generations SET state = 'ended', ended_at = 1000, survivors = ?1",
                [survivors],
            )
            .unwrap();
        let resume = check_lease(&store, &role, &row, &session, true);
        assert_eq!(
            resume.err().map(|cause| cause.details["reason"].clone()),
            refusal.map(|reason| json!(reason)),
            "{survivors}"
        );
    }
}
