//! The `role_handovers` table and the kept first prompt (handover.md 4.6, core-ipc 16.4, 16.6).

#[path = "fixtures/task_store.rs"]
mod task_store;

use std::fs;

use ade_core::store::{
    Change, HandoverRecord, HandoverRequestRecord, HandoverSide, Millis, ProjectRecord, Store,
};
use ade_core::wire::agents::{
    AccountClient, AdapterHandoverDetailedPart, AdapterHandoverFailure, AdapterHandoverKind,
    AdapterHandoverNote, AdapterHandoverNoteReason, AdapterHandoverNoteState, AdapterHandoverPart,
    AdapterHandoverPartState, AdapterHandoverPhase, AdapterHandoverRequest, AdapterHandoverRunning,
    AdapterHandoverUnavailable, AdapterRole, AdapterRoleState,
};
use ade_core::wire::projects::{ProjectOrigin, ProjectState};
use ade_platform::fake::{self, FakeConfig};
use ade_platform::{InstanceGuard, Platform};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::path::Path;
use tempfile::TempDir;

const NOW: Millis = 1_800_000_000_000;
const OWNER_NOTE: &str = "Finish the migration first; marker-7f3a-owner-words.";

struct Fixture {
    root: TempDir,
    platform: Platform,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        Self { root, platform }
    }

    fn open(&self) -> (InstanceGuard, Store) {
        let guard = self.platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(self.platform.paths.as_ref(), &guard).unwrap();
        (guard, store)
    }

    fn database(&self) -> std::path::PathBuf {
        self.platform.paths.dirs().state.join("ade.sqlite3")
    }

    fn project(&self) -> ProjectRecord {
        let path = self.root.path().join("project");
        let dot_git = path.join(".git");
        fs::create_dir_all(&dot_git).unwrap();
        let paths = &self.platform.paths;
        ProjectRecord {
            id: "project-id".into(),
            key: "example".into(),
            name: "Example".into(),
            path: path.display().to_string(),
            canonical_path: paths.canonicalize(&path).unwrap(),
            file_id: paths.file_id(&path).unwrap(),
            common_dir: paths.canonicalize(&dot_git).unwrap(),
            common_dir_file_id: paths.file_id(&dot_git).unwrap(),
            default_branch: Some("main".into()),
            state: ProjectState::Ok,
            origin: ProjectOrigin::Local,
            added_at: NOW,
            updated_at: NOW,
            removed_at: None,
        }
    }
}

fn role(id: &str, key: &str) -> AdapterRole {
    AdapterRole {
        refused_starts: Vec::new(),
        legacy_title: None,
        local: None,
        sandbox: None,
        sandbox_by: None,
        profile: None,
        id: id.into(),
        project_id: "project-id".into(),
        key: key.into(),
        title: key.into(),
        client: AccountClient::ClaudeCode,
        model: None,
        effort: None,
        worktree_id: None,
        terminal_id: None,
        session: None,
        history: Vec::new(),
        state: AdapterRoleState::NeverStarted,
        usage: None,
        created_at: "2026-12-11T09:00:00.000Z".into(),
        updated_at: "2026-12-11T09:00:00.000Z".into(),
        removed_at: None,
        standing: None,
        first_prompt_set: None,
        handover: None,
        control: None,
        recovery: None,
        unread_mail: false,
        unread_mail_count: None,
    }
}

fn side(client: AccountClient, model: &str, session: Option<&str>) -> HandoverSide {
    HandoverSide {
        local: None,
        client,
        model: Some(model.into()),
        effort: None,
        account_id: Some("account".into()),
        session_id: session.map(Into::into),
    }
}

fn record(id: &str, role_id: &str, request: &AdapterHandoverRequest) -> HandoverRecord {
    HandoverRecord {
        id: id.into(),
        role_id: role_id.into(),
        terminal_id: "terminal".into(),
        op_id: "01a254c1-8b60-7100-8100-5eed00000100".into(),
        confirm_op_id: None,
        kind: AdapterHandoverKind::OtherClient,
        from_generation: 3,
        to_generation: None,
        phase: AdapterHandoverPhase::WaitingIdle,
        phase_started_at: NOW,
        deadline_at: Some(NOW + 600_000),
        request: HandoverRequestRecord::new(
            side(AccountClient::ClaudeCode, "opus", Some("session-1")),
            side(AccountClient::Codex, "gpt-5.5", None),
            request,
            true,
        ),
        note: AdapterHandoverNote {
            state: AdapterHandoverNoteState::Pending,
            reason: None,
            bytes: None,
        },
        parts: Vec::new(),
        pack_dir: "/worktree/.adehq/handover/pack".into(),
        pack_sha256: None,
        pack_bytes: None,
        pack_kept: false,
        failure: None,
        created_at: NOW - 1_000,
        ended_at: None,
    }
}

fn plain_request() -> AdapterHandoverRequest {
    AdapterHandoverRequest {
        note: None,
        owner_note: None,
        note_timeout_ms: None,
        confirm: None,
    }
}

fn setup(fixture: &Fixture, store: &mut Store, roles: &[(&str, &str)]) {
    let project = fixture.project();
    let roles: Vec<AdapterRole> = roles.iter().map(|(id, key)| role(id, key)).collect();
    let mut changes = vec![Change::PutProject(&project)];
    changes.extend(roles.iter().map(|role| Change::PutRole(role, NOW)));
    store.apply(&changes).unwrap();
}

#[test]
fn a_row_is_written_and_read_back_in_each_phase() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    setup(&fixture, &mut store, &[("role-a", "lead")]);
    let mut row = record("handover-a", "role-a", &plain_request());
    let part = AdapterHandoverPart::Transcript(AdapterHandoverDetailedPart {
        state: AdapterHandoverPartState::Unavailable,
        file: "transcript.md".into(),
        bytes: 0,
        reason: Some(AdapterHandoverUnavailable::SessionPending),
        detail: None,
    });

    // The phases of one handover that goes through, in order.
    let steps = [
        (
            AdapterHandoverPhase::WaitingIdle,
            AdapterHandoverRunning::Outgoing,
        ),
        (
            AdapterHandoverPhase::RequestingNote,
            AdapterHandoverRunning::Outgoing,
        ),
        (
            AdapterHandoverPhase::Stopping,
            AdapterHandoverRunning::Outgoing,
        ),
        (AdapterHandoverPhase::Building, AdapterHandoverRunning::None),
        (
            AdapterHandoverPhase::Confirming,
            AdapterHandoverRunning::None,
        ),
        (AdapterHandoverPhase::Starting, AdapterHandoverRunning::None),
        (AdapterHandoverPhase::Done, AdapterHandoverRunning::Incoming),
    ];
    for (index, (phase, running)) in steps.into_iter().enumerate() {
        row.phase = phase;
        row.phase_started_at = NOW + index as Millis;
        row.deadline_at = matches!(
            phase,
            AdapterHandoverPhase::WaitingIdle | AdapterHandoverPhase::RequestingNote
        )
        .then_some(NOW + 600_000);
        if phase == AdapterHandoverPhase::RequestingNote {
            row.note.state = AdapterHandoverNoteState::Pending;
        }
        if phase == AdapterHandoverPhase::Building {
            row.note = AdapterHandoverNote {
                state: AdapterHandoverNoteState::Failed,
                reason: Some(AdapterHandoverNoteReason::Timeout),
                bytes: None,
            };
        }
        if phase == AdapterHandoverPhase::Confirming {
            row.parts = vec![part.clone()];
            row.pack_sha256 = Some("ab".repeat(32));
            row.pack_bytes = Some(18_400);
            row.pack_kept = true;
        }
        if phase == AdapterHandoverPhase::Starting {
            row.confirm_op_id = Some("01a254c1-8b60-7100-8100-5eed00000101".into());
        }
        if phase == AdapterHandoverPhase::Done {
            row.to_generation = Some(4);
            row.ended_at = Some(NOW + 100);
        }
        store.apply(&[Change::PutHandover(&row)]).unwrap();

        let read = store.handover("handover-a").unwrap().unwrap();
        assert_eq!(read, row, "{phase:?}");
        assert_eq!(read.unfinished(), phase != AdapterHandoverPhase::Done);
        let view = read.stored_view();
        assert_eq!(view.phase, phase);
        assert_eq!(view.running, running, "{phase:?}");
        assert!(!view.input_held);
        assert_eq!(view.from.generation, 3);
        assert_eq!(view.from.session_id.as_deref(), Some("session-1"));
        assert_eq!(view.to.generation, row.to_generation);
        assert_eq!(view.to.client, AccountClient::Codex);
        assert_eq!(view.parts, row.parts);
        assert_eq!(view.pack_kept, row.pack_kept);
        assert_eq!(
            store.unfinished_handover("role-a").unwrap().is_some(),
            phase != AdapterHandoverPhase::Done
        );
    }

    // The columns that never change are not overwritten by a later write.
    let mut tampered = row.clone();
    tampered.op_id = "other".into();
    tampered.pack_dir = "/elsewhere".into();
    tampered.from_generation = 99;
    store.apply(&[Change::PutHandover(&tampered)]).unwrap();
    let read = store.handover("handover-a").unwrap().unwrap();
    assert_eq!(read.op_id, row.op_id);
    assert_eq!(read.pack_dir, row.pack_dir);
    assert_eq!(read.from_generation, 3);
}

#[test]
fn a_failed_and_a_cancelled_handover_keep_what_stopped_them() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    setup(
        &fixture,
        &mut store,
        &[("role-a", "lead"), ("role-b", "design"), ("role-c", "qa")],
    );
    let mut failed = record("handover-failed", "role-a", &plain_request());
    failed.phase = AdapterHandoverPhase::Failed;
    failed.failure = Some(AdapterHandoverFailure {
        code: "timeout".into(),
        phase: AdapterHandoverPhase::Stopping,
        what: Some("stop".into()),
        reason: Some("stop".into()),
        message: Some("The handover step timed out".into()),
    });
    failed.ended_at = Some(NOW + 5);
    let mut cancelled = record("handover-cancelled", "role-b", &plain_request());
    cancelled.phase = AdapterHandoverPhase::Cancelled;
    cancelled.confirm_op_id = Some("01a254c1-8b60-7100-8100-5eed00000102".into());
    cancelled.ended_at = Some(NOW + 6);
    // A handover that found the agent busy leaves the old one running.
    let mut busy = record("handover-busy", "role-c", &plain_request());
    busy.phase = AdapterHandoverPhase::Failed;
    busy.failure = Some(AdapterHandoverFailure {
        code: "not_idle".into(),
        phase: AdapterHandoverPhase::WaitingIdle,
        what: None,
        reason: None,
        message: None,
    });
    busy.ended_at = Some(NOW + 7);
    store
        .apply(&[
            Change::PutHandover(&failed),
            Change::PutHandover(&cancelled),
            Change::PutHandover(&busy),
        ])
        .unwrap();
    for row in [&failed, &cancelled, &busy] {
        assert_eq!(&store.handover(&row.id).unwrap().unwrap(), row);
        assert!(!row.unfinished());
    }
    let view = failed.stored_view();
    assert_eq!(view.failure, failed.failure);
    assert_eq!(view.running, AdapterHandoverRunning::None);
    assert_eq!(
        cancelled.stored_view().running,
        AdapterHandoverRunning::None
    );
    assert_eq!(busy.stored_view().running, AdapterHandoverRunning::Outgoing);
    assert!(store.unfinished_handovers().unwrap().is_empty());
}

#[test]
fn one_handover_per_role_may_be_unfinished() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    setup(
        &fixture,
        &mut store,
        &[("role-a", "lead"), ("role-b", "design")],
    );
    let first = record("handover-1", "role-a", &plain_request());
    let second = record("handover-2", "role-a", &plain_request());
    let other = record("handover-3", "role-b", &plain_request());
    store.apply(&[Change::PutHandover(&first)]).unwrap();
    assert!(store.apply(&[Change::PutHandover(&second)]).is_err());
    // A refused write leaves nothing of it, also next to a write that would pass.
    assert!(
        store
            .apply(&[Change::PutHandover(&other), Change::PutHandover(&second)])
            .is_err()
    );
    assert!(store.handover("handover-2").unwrap().is_none());
    assert!(store.handover("handover-3").unwrap().is_none());
    let unfinished = store.unfinished_handovers().unwrap();
    assert_eq!(unfinished.len(), 1);
    assert_eq!(unfinished[0].id, "handover-1");

    // Once the first has ended, the role may start another, and the newest one is the role's.
    let mut ended = first.clone();
    ended.phase = AdapterHandoverPhase::Cancelled;
    ended.ended_at = Some(NOW + 1);
    store.apply(&[Change::PutHandover(&ended)]).unwrap();
    let mut later = second.clone();
    later.created_at = NOW + 10;
    store.apply(&[Change::PutHandover(&later)]).unwrap();
    store.apply(&[Change::PutHandover(&other)]).unwrap();
    assert_eq!(
        store.latest_handover("role-a").unwrap().unwrap().id,
        "handover-2"
    );
    assert_eq!(
        store.unfinished_handover("role-a").unwrap().unwrap().id,
        "handover-2"
    );
    let ids: Vec<String> = store
        .handovers_of("role-a")
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(ids, ["handover-1", "handover-2"]);
    assert_eq!(store.unfinished_handovers().unwrap().len(), 2);
    assert!(store.latest_handover("role-none").unwrap().is_none());
}

#[test]
fn the_owners_note_never_reaches_any_column() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    setup(&fixture, &mut store, &[("role-a", "lead")]);
    let request = AdapterHandoverRequest {
        note: None,
        owner_note: Some(OWNER_NOTE.into()),
        note_timeout_ms: Some(120_000),
        confirm: Some(false),
    };
    let row = record("handover-a", "role-a", &request);
    // The record keeps that there was a note and the request's modes.
    assert!(row.request.owner_note_set);
    assert_eq!(row.request.note_timeout_ms, 120_000);
    assert!(!row.request.confirm);
    assert!(!format!("{row:?}").contains("marker-7f3a"));
    store.apply(&[Change::PutHandover(&row)]).unwrap();
    let mut later = row.clone();
    later.phase = AdapterHandoverPhase::Building;
    later.note = AdapterHandoverNote {
        state: AdapterHandoverNoteState::Received,
        reason: None,
        bytes: Some(3_411),
    };
    store.apply(&[Change::PutHandover(&later)]).unwrap();

    // Every column of every table, as text.
    let connection = Connection::open(fixture.database()).unwrap();
    let tables: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT GLOB 'sqlite_*'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(tables.iter().any(|table| table == "role_handovers"));
    for table in &tables {
        let mut statement = connection
            .prepare(&format!("SELECT * FROM {table}"))
            .unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for column in 0..columns {
                let text = match row.get_ref(column).unwrap() {
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                        String::from_utf8_lossy(bytes).into_owned()
                    }
                    other => format!("{other:?}"),
                };
                assert!(!text.contains("marker-7f3a"), "{table} column {column}");
            }
        }
    }
    let stored: String = connection
        .query_row(
            "SELECT request FROM role_handovers WHERE id = 'handover-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored["owner_note_set"], true);
    assert!(stored.get("owner_note").is_none());
    drop(connection);
    drop(store);
    // Nor does it reach the database files, the log of committed pages included.
    for file in ["ade.sqlite3", "ade.sqlite3-wal"] {
        let path = fixture.platform.paths.dirs().state.join(file);
        if let Ok(bytes) = fs::read(path) {
            assert!(
                !bytes.windows(11).any(|window| window == b"marker-7f3a"),
                "{file}"
            );
        }
    }
}

#[test]
fn handovers_of_removed_roles_go_after_ninety_days_unless_unfinished() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    setup(
        &fixture,
        &mut store,
        &[("role-a", "lead"), ("role-b", "design"), ("role-c", "qa")],
    );
    let mut ended = record("handover-ended", "role-a", &plain_request());
    ended.phase = AdapterHandoverPhase::Done;
    ended.ended_at = Some(NOW);
    let mut live_role = record("handover-live-role", "role-b", &plain_request());
    live_role.phase = AdapterHandoverPhase::Done;
    live_role.ended_at = Some(NOW);
    let open = record("handover-open", "role-c", &plain_request());
    store
        .apply(&[
            Change::PutHandover(&ended),
            Change::PutHandover(&live_role),
            Change::PutHandover(&open),
            Change::RemoveRole {
                role: "role-a",
                by: None,
                at: NOW,
            },
            Change::RemoveRole {
                role: "role-c",
                by: None,
                at: NOW,
            },
        ])
        .unwrap();
    let day: Millis = 86_400_000;
    store.retain(NOW + 89 * day).unwrap();
    assert!(store.handover("handover-ended").unwrap().is_some());
    store.retain(NOW + 91 * day).unwrap();
    // The removed role's ended handover is gone; the live role's stays while the role exists, and
    // an unfinished one is never deleted by age.
    assert!(store.handover("handover-ended").unwrap().is_none());
    assert!(store.handover("handover-live-role").unwrap().is_some());
    assert!(store.handover("handover-open").unwrap().is_some());
}

#[test]
fn a_role_removal_is_not_blocked_by_its_handover_rows_and_keeps_them() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    setup(&fixture, &mut store, &[("role-a", "lead")]);
    let mut done = record("handover-a", "role-a", &plain_request());
    done.phase = AdapterHandoverPhase::Done;
    done.ended_at = Some(NOW);
    store.apply(&[Change::PutHandover(&done)]).unwrap();
    store
        .apply(&[Change::RemoveRole {
            role: "role-a",
            by: None,
            at: NOW + 1,
        }])
        .unwrap();
    assert!(store.handover("handover-a").unwrap().is_some());
    // A handover of a role that does not exist is refused by the foreign key.
    let orphan = record("handover-orphan", "role-none", &plain_request());
    assert!(store.apply(&[Change::PutHandover(&orphan)]).is_err());
}

#[test]
fn the_first_prompt_stays_after_a_start_and_goes_with_the_role() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let project = fixture.project();
    let waiting = role("role-a", "lead");
    let other = role("role-b", "design");
    store
        .apply(&[
            Change::PutProject(&project),
            Change::PutWaitingRole {
                role: &waiting,
                standing: None,
                first_prompt: Some("Draw the screens"),
                at: NOW,
            },
            Change::PutWaitingRole {
                role: &other,
                standing: None,
                first_prompt: Some("Review the plan"),
                at: NOW,
            },
        ])
        .unwrap();
    assert_eq!(
        store.first_prompt("role-a").unwrap().as_deref(),
        Some("Draw the screens")
    );
    // The first start writes the role as it does today; it no longer clears the brief.
    let mut started = waiting.clone();
    started.state = AdapterRoleState::Running;
    store.apply(&[Change::PutRole(&started, NOW + 1)]).unwrap();
    assert_eq!(
        store.first_prompt("role-a").unwrap().as_deref(),
        Some("Draw the screens")
    );
    let connection = Connection::open(fixture.database()).unwrap();
    let stored: Option<String> = connection
        .query_row(
            "SELECT first_prompt FROM roles WHERE id = 'role-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored.as_deref(), Some("Draw the screens"));
    drop(connection);

    // The removal of a role that has started deletes the brief in its own transaction.
    store
        .apply(&[Change::RemoveRole {
            role: "role-a",
            by: None,
            at: NOW + 2,
        }])
        .unwrap();
    // So does the removal of a project's roles.
    store
        .apply(&[Change::RemoveProjectRoles {
            project_id: &project.id,
            at: NOW + 3,
        }])
        .unwrap();
    let connection = Connection::open(fixture.database()).unwrap();
    for id in ["role-a", "role-b"] {
        let (removed_at, prompt): (Option<i64>, Option<String>) = connection
            .query_row(
                "SELECT removed_at, first_prompt FROM roles WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(removed_at.is_some(), "{id}");
        assert_eq!(prompt, None, "{id}");
    }
}

fn part_json(kind: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut part = serde_json::json!({
        "kind": kind, "state": "included", "file": "part.md", "bytes": 10
    });
    for (key, value) in extra.as_object().unwrap() {
        part[key] = value.clone();
    }
    part
}

#[test]
fn a_part_carries_only_the_detail_of_its_kind() {
    use serde_json::json;
    let details = [
        ("owner_note", json!({"chars": 40})),
        ("task", json!({"title": "Fix it", "task_id": "T-1"})),
        (
            "instructions",
            json!({"files": [{"path": "AGENTS.md", "state": "copied", "bytes": 7}]}),
        ),
        (
            "worktree",
            json!({
                "branch": "main", "default_branch": "main", "ahead_of_default": 0,
                "behind_default": 0, "commits_listed": 0, "commits_more": 0, "staged": 0,
                "unstaged": 0, "conflicted": 0, "untracked": 0,
                "diff": {"files": 0, "insertions": 0, "deletions": 0}
            }),
        ),
        (
            "transcript",
            json!({"turns": 3, "items": 9, "tool_results_left_out": 2}),
        ),
        ("messages", json!({"open": 1, "included": 2})),
        ("sessions", json!({"earlier": 2, "transcript_path": true})),
    ];

    // Each kind takes its own detail, and what is read back is written back unchanged and
    // carries the tag of its kind.
    for (kind, detail) in &details {
        let wire = part_json(kind, json!({"detail": detail}));
        let part: AdapterHandoverPart = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&part).unwrap(), wire, "{kind}");
        assert_eq!(
            serde_json::to_value(part.kind()).unwrap(),
            json!(kind),
            "{kind}"
        );
    }
    for kind in ["header", "role", "note"] {
        let wire = part_json(kind, json!({}));
        let part: AdapterHandoverPart = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&part).unwrap(), wire, "{kind}");
        assert_eq!(serde_json::to_value(part.kind()).unwrap(), json!(kind));
    }

    // A detail of another kind, a detail on a kind that has none and a source on a part that is
    // not the task are all refused, so no such part is stored or shown.
    for (kind, detail) in &details {
        for (other, _) in &details {
            if other == kind {
                continue;
            }
            let wire = part_json(other, json!({"detail": detail}));
            assert!(
                serde_json::from_value::<AdapterHandoverPart>(wire).is_err(),
                "a {other} part took the detail of {kind}"
            );
        }
        for plain in ["header", "role", "note"] {
            let wire = part_json(plain, json!({"detail": detail}));
            assert!(serde_json::from_value::<AdapterHandoverPart>(wire).is_err());
        }
    }
    for kind in ["header", "worktree", "transcript"] {
        let wire = part_json(kind, json!({"source": "role_brief"}));
        assert!(
            serde_json::from_value::<AdapterHandoverPart>(wire).is_err(),
            "{kind}"
        );
    }
    assert!(serde_json::from_value::<AdapterHandoverPart>(part_json("diff", json!({}))).is_err());
}

#[test]
fn a_populated_v7_store_opens_with_its_data_and_one_backup_per_step() {
    let fixture = Fixture::new();
    fixture
        .platform
        .paths
        .ensure_private_dir(&fixture.platform.paths.dirs().state)
        .unwrap();
    {
        let connection = Connection::open(fixture.database()).unwrap();
        task_store::legacy_schema(&connection, 7);
        connection
            .execute_batch(
                "INSERT INTO projects (
                    id, key, name, path, canonical_path, file_id, common_dir, common_dir_file_id,
                    state, added_at, updated_at
                 ) VALUES ('project-id', 'example', 'Example', '/p', '/p', '1:2', '/p/.git', '1:3', 'ok', 1, 2);
                 INSERT INTO roles (
                    id, project_id, key, title, client, state, created_at, updated_at, first_prompt, standing
                 ) VALUES ('role-a', 'project-id', 'lead', 'Lead', 'codex', 'never_started', 1, 2,
                    'Draw the screens', '{\"area\":\"design\",\"reason\":\"owner asked\"}');
                 INSERT INTO project_creations (id, op_id, key, name, kind, path, canonical_path,
                   agent_mode, plan, plan_hash, args, steps, project_id, state, left_paths,
                   created_at, updated_at)
                 VALUES ('creation-a', 'op-a', 'made', 'Made', 'new', '/p/made', '/p/made',
                   'single', '{}', 'hash', '{\"brief\":\"kept\"}', '{}', 'project-id', 'failed',
                   '[]', 1, 2);",
            )
            .unwrap();
    }

    let (_guard, mut store) = fixture.open();
    let connection = Connection::open(fixture.database()).unwrap();
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 54);
    assert_eq!(store.status().unwrap().schema_version, Some(54));

    // What v7 wrote is still there.
    assert_eq!(
        store.first_prompt("role-a").unwrap().as_deref(),
        Some("Draw the screens")
    );
    let standing: Option<String> = connection
        .query_row(
            "SELECT standing FROM roles WHERE id = 'role-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        standing.as_deref(),
        Some("{\"area\":\"design\",\"reason\":\"owner asked\"}")
    );
    let creation: (String, String, Option<String>) = connection
        .query_row("SELECT id, state, args FROM project_creations", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(
        creation,
        (
            "creation-a".to_owned(),
            "failed".to_owned(),
            Some("{\"brief\":\"kept\"}".to_owned())
        )
    );

    // The new table is there, empty, and takes a row.
    let rows: i64 = connection
        .query_row("SELECT count(*) FROM role_handovers", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    let row = record("handover-a", "role-a", &plain_request());
    store.apply(&[Change::PutHandover(&row)]).unwrap();
    assert_eq!(store.handover("handover-a").unwrap().unwrap(), row);

    // Each step has its own backup. The v7 backup still has the v7 data and no handover table.
    let backups: Vec<(i64, i64, String)> = connection
        .prepare("SELECT from_version, to_version, path FROM backups ORDER BY from_version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(backups.len(), 47, "{backups:?}");
    assert_eq!((backups[0].0, backups[0].1), (7, 8));
    assert_eq!((backups[1].0, backups[1].1), (8, 9));
    assert_eq!((backups[2].0, backups[2].1), (9, 10));
    assert_eq!((backups[3].0, backups[3].1), (10, 11));
    assert_eq!((backups[4].0, backups[4].1), (11, 12));
    assert_eq!((backups[5].0, backups[5].1), (12, 13));
    assert_eq!((backups[6].0, backups[6].1), (13, 14));
    assert_eq!((backups[7].0, backups[7].1), (14, 15));
    assert_eq!((backups[8].0, backups[8].1), (15, 16));
    assert_eq!((backups[9].0, backups[9].1), (16, 17));
    assert_eq!((backups[10].0, backups[10].1), (17, 18));
    assert_eq!((backups[11].0, backups[11].1), (18, 19));
    assert_eq!((backups[12].0, backups[12].1), (19, 20));
    assert_eq!((backups[13].0, backups[13].1), (20, 21));
    assert_eq!((backups[14].0, backups[14].1), (21, 22));
    assert_eq!((backups[15].0, backups[15].1), (22, 23));
    assert_eq!((backups[16].0, backups[16].1), (23, 24));
    assert_eq!((backups[17].0, backups[17].1), (24, 25));
    assert_eq!((backups[18].0, backups[18].1), (25, 26));
    assert_eq!((backups[19].0, backups[19].1), (26, 27));
    assert_eq!((backups[20].0, backups[20].1), (27, 28));
    assert_eq!((backups[21].0, backups[21].1), (28, 29));
    assert_eq!((backups[22].0, backups[22].1), (29, 30));
    assert_eq!((backups[23].0, backups[23].1), (30, 31));
    assert_eq!((backups[24].0, backups[24].1), (31, 32));
    assert_eq!((backups[25].0, backups[25].1), (32, 33));
    assert_eq!((backups[26].0, backups[26].1), (33, 34));
    assert_eq!((backups[27].0, backups[27].1), (34, 35));
    assert_eq!((backups[28].0, backups[28].1), (35, 36));
    assert_eq!((backups[29].0, backups[29].1), (36, 37));
    assert_eq!((backups[30].0, backups[30].1), (37, 38));
    assert_eq!((backups[31].0, backups[31].1), (38, 39));
    assert_eq!((backups[32].0, backups[32].1), (39, 40));
    assert_eq!((backups[33].0, backups[33].1), (40, 41));
    assert_eq!((backups[34].0, backups[34].1), (41, 42));
    assert_eq!((backups[35].0, backups[35].1), (42, 43));
    assert_eq!((backups[36].0, backups[36].1), (43, 44));
    assert_eq!((backups[37].0, backups[37].1), (44, 45));
    assert_eq!((backups[38].0, backups[38].1), (45, 46));
    assert_eq!((backups[39].0, backups[39].1), (46, 47));
    assert_eq!((backups[40].0, backups[40].1), (47, 48));
    assert_eq!((backups[41].0, backups[41].1), (48, 49));
    assert_eq!((backups[42].0, backups[42].1), (49, 50));
    assert_eq!((backups[43].0, backups[43].1), (50, 51));
    assert_eq!((backups[44].0, backups[44].1), (51, 52));
    assert_eq!((backups[45].0, backups[45].1), (52, 53));
    assert_eq!((backups[46].0, backups[46].1), (53, 54));
    // The row holds the file's name; the file is in the backups folder.
    let backup_path = fixture
        .platform
        .paths
        .dirs()
        .state
        .join("backups")
        .join(&backups[0].2);
    assert!(backup_path.is_file(), "{backup_path:?}");
    let backup =
        Connection::open_with_flags(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let backup_version: u32 = backup
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(backup_version, 7);
    let kept: String = backup
        .query_row(
            "SELECT first_prompt FROM roles WHERE id = 'role-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, "Draw the screens");
    assert!(backup.prepare("SELECT 1 FROM role_handovers").is_err());
    let last = store.status().unwrap().last_backup.unwrap();
    assert_eq!(
        Path::new(&last).file_name().unwrap().to_str().unwrap(),
        backups.last().unwrap().2
    );
}
