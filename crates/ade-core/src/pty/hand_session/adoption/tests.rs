use super::*;
use std::{
    fs::FileTimes,
    time::{Duration, UNIX_EPOCH},
};

const STARTED: i64 = 1_735_689_600_000;
const FIRST: &str = "78d517ba-5761-4e1e-9929-70ceefcdbb01";
const SECOND: &str = "78d517ba-5761-4e1e-9929-70ceefcdbb02";

fn agent(home: &Path, client: ForegroundClient) -> PlainAgent {
    PlainAgent {
        client: match client {
            ForegroundClient::ClaudeCode => AccountClient::ClaudeCode,
            ForegroundClient::Codex => AccountClient::Codex,
        },
        home: home.to_owned(),
        foreground: ForegroundSession {
            client,
            pid: 1,
            started_ms: STARTED,
            cwd: "/workspace/project".into(),
            home: Some(home.to_owned()),
        },
    }
}

fn write(path: &Path, row: Value, modified_ms: i64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("{row}\n")).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            FileTimes::new()
                .set_modified(UNIX_EPOCH + Duration::from_millis(modified_ms.try_into().unwrap())),
        )
        .unwrap();
}

fn claude(agent: &PlainAgent, id: &str, written: i64) {
    let path = agent
        .home
        .join("projects/-workspace-project")
        .join(format!("{id}.jsonl"));
    write(
        &path,
        serde_json::json!({
            "type": "user", "sessionId": id, "cwd": agent.foreground.cwd,
            "timestamp": DateTime::<Utc>::from_timestamp_millis(written).unwrap().to_rfc3339(),
        }),
        written,
    );
}

#[test]
fn adoption_chooses_a_second_transcript_written_after_the_display_window() {
    let home = tempfile::tempdir().unwrap();
    let agent = agent(home.path(), ForegroundClient::ClaudeCode);
    claude(&agent, FIRST, STARTED + 1_000);
    claude(&agent, SECOND, STARTED + START_WINDOW_MS + 60_000);
    let display = find_session(agent.client, &agent.home, &agent.foreground.cwd, STARTED).unwrap();
    assert_eq!(display.id, FIRST);
    assert_eq!(agent.latest().unwrap().unwrap().file.id, SECOND);
}

#[test]
fn an_agent_that_has_not_written_a_transcript_can_start_fresh() {
    let home = tempfile::tempdir().unwrap();
    let agent = agent(home.path(), ForegroundClient::ClaudeCode);
    assert!(agent.latest().unwrap().is_none());

    claude(&agent, FIRST, STARTED - 60_000);
    assert!(agent.latest().unwrap().is_none());

    claude(&agent, SECOND, STARTED + 3 * START_WINDOW_MS);
    assert_eq!(agent.latest().unwrap().unwrap().file.id, SECOND);
}

#[test]
fn codex_adoption_finds_the_latest_rollout_across_days() {
    let home = tempfile::tempdir().unwrap();
    let agent = agent(home.path(), ForegroundClient::Codex);
    for (id, day, written, cwd) in [
        (FIRST, "01", STARTED + 1_000, "/workspace/project"),
        (SECOND, "03", STARTED + 2 * 86_400_000, "/workspace/project"),
        (
            "78d517ba-5761-4e1e-9929-70ceefcdbb03",
            "04",
            STARTED + 3 * 86_400_000,
            "/workspace/elsewhere",
        ),
    ] {
        let path = home
            .path()
            .join(format!("sessions/2025/01/{day}/rollout-{id}.jsonl"));
        write(
            &path,
            serde_json::json!({
                "type": "session_meta",
                "payload": {
                    "id": id, "cwd": cwd,
                    "timestamp": DateTime::<Utc>::from_timestamp_millis(written).unwrap().to_rfc3339(),
                },
            }),
            written,
        );
    }
    assert_eq!(agent.latest().unwrap().unwrap().file.id, SECOND);
}

#[test]
fn a_second_live_plain_agent_must_match_home_and_folder_and_predate_the_write() {
    let home = tempfile::tempdir().unwrap();
    let source = agent(home.path(), ForegroundClient::ClaudeCode);
    claude(&source, FIRST, STARTED + 10_000);
    let transcript = source.latest().unwrap().unwrap();
    let mut other = agent(home.path(), ForegroundClient::ClaudeCode);
    other.foreground.pid = 2;
    assert!(other.could_own(&source, &transcript));

    other.foreground.started_ms = STARTED + 20_000;
    assert!(!other.could_own(&source, &transcript));
    other.foreground.started_ms = STARTED;
    other.foreground.cwd = "/workspace/elsewhere".into();
    assert!(!other.could_own(&source, &transcript));
    other.foreground.cwd.clone_from(&source.foreground.cwd);
    other.home = home.path().join("another-account");
    assert!(!other.could_own(&source, &transcript));
}

#[test]
fn adoption_skips_the_newest_transcript_when_it_belongs_to_a_stopped_role() {
    let root = tempfile::tempdir().unwrap();
    let (platform, _) =
        ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root.path())).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let db = rusqlite::Connection::open(store.status().unwrap().path).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
           VALUES ('role', 'other-project', 'worker', 'Worker', 'claude_code', 'ended', 0, 0);
         INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
           env_names, cols, rows, state, generation, position, created_at, updated_at, role_id)
           VALUES ('tab', 'other-project', '/workspace/project', '/workspace/project', 'sh',
             '[]', '[]', 80, 24, 'exited', 1, 0, 0, 0, 'role');",
    )
    .unwrap();
    db.execute(
        "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
           core_instance, started_at, ended_at, survivors, launch)
           VALUES ('tab', 1, 'ended', 'boot', 'session', '/workspace/project', 'core', 0, 1, 'none', ?1)",
        [serde_json::json!({
            "client": "claude_code",
            "adapter": {"leased_sessions": [SECOND]},
        })
        .to_string()],
    )
    .unwrap();

    let agent = agent(root.path(), ForegroundClient::ClaudeCode);
    claude(&agent, FIRST, STARTED + 1_000);
    claude(&agent, SECOND, STARTED + 2_000);
    assert_eq!(agent.latest().unwrap().unwrap().file.id, SECOND);
    assert!(
        store
            .claude_lease(SECOND, "new-role", agent.client)
            .unwrap()
            .is_none()
    );

    let owned = store.role_session_ids(agent.client).unwrap();
    let chosen = RecentTranscript::latest_unowned(agent.transcripts().unwrap(), &owned).unwrap();
    assert_eq!(chosen.file.id, FIRST);

    fs::remove_file(chosen.file.path).unwrap();
    assert!(RecentTranscript::latest_unowned(agent.transcripts().unwrap(), &owned).is_none());
}
