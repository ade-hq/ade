use std::fs;
use std::sync::{Arc, Barrier, Mutex};

use ade_core::store::{
    Admission, CarriedFile, Change, Completion, EndReason, GenerationRecord, GenerationState,
    Millis, MoveRecord, OperationLookup, OperationProgress, OperationRequest, OperationScope,
    OperationTarget, ProjectRecord, Retention, Store, StoreError, TerminalRecord, UnitKind,
    WorktreeRecord, hash_arguments,
};
use ade_core::wire::JsonObject;
use ade_core::wire::accounts::{
    AccountBinding, AccountClient, MoveOutcome, MoveState, MoveTrigger, ResolvedBy,
};
use ade_core::wire::common::{AuthScheme, Error, Principal, PrincipalKind, Size, StoreState};
use ade_core::wire::projects::{ProjectOrigin, ProjectState};
use ade_core::wire::terminals::{self, Shell, Survivors};
use ade_core::wire::worktrees::{self, Location, Lock, Origin, PathIssue};
use ade_platform::fake::{self, FakeConfig};
use ade_platform::{
    BootId, Containment, ExitStatus, InstanceGuard, Platform, ProcessIdentity, RecordedTree,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

const NOW: Millis = 1_800_000_000_000;
const DAY: Millis = 86_400_000;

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

    fn worktree(&self, project: &ProjectRecord, op_id: Option<Uuid>) -> WorktreeRecord {
        let path = self.root.path().join("worktree");
        fs::create_dir_all(&path).unwrap();
        let paths = &self.platform.paths;
        WorktreeRecord {
            id: "worktree-id".into(),
            project_id: project.id.clone(),
            path: path.display().to_string(),
            canonical_path: Some(paths.canonicalize(&path).unwrap()),
            file_id: Some(paths.file_id(&path).unwrap()),
            admin_dir: Some(project.common_dir.clone()),
            location: Location::Sibling,
            origin: Origin::Ade,
            task: Some("store-test".into()),
            branch: Some("task".into()),
            head: Some("13".repeat(20)),
            base_commit: Some("21".repeat(20)),
            state: worktrees::State::Removing,
            prior_state: Some(worktrees::State::Ready),
            locked: Some(Lock { reason: None }),
            prunable_reason: None,
            path_issue: None,
            failure: None,
            created_op: op_id,
            created_at: NOW,
            updated_at: NOW,
            seen_at: Some(NOW),
        }
    }
}

fn terminal(project: &ProjectRecord, worktree: Option<&WorktreeRecord>) -> TerminalRecord {
    TerminalRecord {
        id: "terminal-id".into(),
        project_id: Some(project.id.clone()),
        worktree_id: worktree.map(|record| record.id.clone()),
        cwd: worktree.map_or_else(|| project.path.clone(), |record| record.path.clone()),
        cwd_canonical: worktree
            .and_then(|record| record.canonical_path.clone())
            .unwrap_or_else(|| project.canonical_path.clone()),
        shell: Shell {
            program: "/bin/sh".into(),
            args: vec!["-l".into()],
        },
        env_names: vec!["EXAMPLE".into()],
        title_user: Some("Task".into()),
        size: Size {
            cols: 120,
            rows: 35,
        },
        state: terminals::State::Starting,
        generation: 1,
        position: 8,
        created_at: NOW,
        updated_at: NOW,
        closed_at: None,
    }
}

fn tree() -> RecordedTree {
    let root = ProcessIdentity {
        pid: 3,
        started: "12345678901234567890".into(),
        boot: "boot-1".into(),
    };
    RecordedTree {
        tag: "terminal-id:1".into(),
        containment: Containment::Session { sid: 3, tty: None },
        root,
        members: Vec::new(),
    }
}

fn generation(terminal: &TerminalRecord, op_id: Uuid) -> GenerationRecord {
    GenerationRecord {
        terminal_id: terminal.id.clone(),
        n: terminal.generation,
        op_id: Some(op_id),
        state: GenerationState::Ended,
        boot: BootId::Known("boot-1".into()),
        process: Some(tree().root),
        tree: Some(tree()),
        unit_kind: UnitKind::Session,
        cwd_canonical: terminal.cwd_canonical.clone(),
        core_instance: "instance-id".into(),
        started_at: NOW,
        ended_at: Some(NOW + 2),
        end_reason: Some(EndReason::CoreCrash),
        exit_status: Some(ExitStatus::UnixSignal {
            signal: 1,
            name: Some("SIGHUP".into()),
            core_dumped: false,
        }),
        forced: Some(true),
        final_seq: Some(73),
        survivors: Survivors::Possible,
    }
}

fn args(value: Value) -> JsonObject {
    value.as_object().unwrap().clone()
}

fn id(at: Millis, salt: u64) -> Uuid {
    Uuid::from_u128(((at as u128) << 80) | (7_u128 << 76) | (2_u128 << 62) | u128::from(salt))
}

fn request(at: Millis, salt: u64) -> OperationRequest {
    OperationRequest {
        op_id: id(at, salt),
        op: "worktree.remove".into(),
        args_hash: hash_arguments(&args(json!({ "worktree_id": "worktree-id" }))).unwrap(),
        target: Some(OperationTarget {
            kind: "worktree".into(),
            id: "worktree-id".into(),
        }),
        scope: OperationScope {
            requester: None,
            project_id: Some("project-id".into()),
            task: Some("store-test".into()),
            terminal_id: None,
            generation: None,
        },
        principal: Principal {
            kind: PrincipalKind::Owner,
            via: AuthScheme::Peer,
            role_id: None,
            project_id: None,
            generation: None,
            device_id: None,
            set: None,
            session: None,
        },
        core_instance: "instance-id".into(),
    }
}

fn progress() -> OperationProgress {
    OperationProgress {
        phase: Some("prepared".into()),
        plan: Some(args(json!({"branch": "task", "mode": "existing"}))),
        trees: Vec::new(),
        unit_kind: Some(UnitKind::Unknown),
        survivors: Survivors::None,
    }
}

fn failure(admitted: bool) -> Completion {
    Completion::Failed(Error {
        code: "interrupted".into(),
        message: "Interrupted".into(),
        retryable: false,
        admitted,
        details: args(json!({"phase": "removing"})),
    })
}

#[test]
fn argument_hash_follows_jcs_and_omits_environment_values() {
    let arguments = args(json!({
        "\u{e000}": "later",
        "\u{1f600}": "earlier",
        "numbers": [1e30, 1e20, 1e-6, 1e-7, -0.0, 333_333_333.333_333_3],
        "env": [{"value": "example secret", "name": "EXAMPLE"}],
    }));
    let expected: [u8; 32] = Sha256::digest(
        r#"{"env":[{"name":"EXAMPLE","value":""}],"numbers":[1e+30,100000000000000000000,0.000001,1e-7,0,333333333.3333333],"😀":"earlier","":"later"}"#.as_bytes()
    ).into();
    assert_eq!(hash_arguments(&arguments).unwrap(), expected);
    let mut retry = arguments;
    retry.get_mut("env").unwrap()[0]["value"] = json!("another example secret");
    assert_eq!(hash_arguments(&retry).unwrap(), expected);
    retry.get_mut("env").unwrap()[0]["name"] = json!("OTHER");
    assert_ne!(hash_arguments(&retry).unwrap(), expected);
}

#[test]
fn registry_and_generation_metadata_survive_reopen() {
    let fixture = Fixture::new();
    let mut project = fixture.project();
    let mut worktree = fixture.worktree(&project, None);
    let mut terminal = terminal(&project, Some(&worktree));
    let operation = request(NOW, 1);
    let generation = generation(&terminal, operation.op_id);
    {
        let (_guard, mut store) = fixture.open();
        assert_eq!(
            store
                .admit(
                    &operation,
                    &progress(),
                    NOW,
                    &[
                        Change::PutProject(&project),
                        Change::PutWorktree(&worktree),
                        Change::PutTerminal(&terminal),
                        Change::PutGeneration(&generation),
                    ]
                )
                .unwrap(),
            Admission::Admitted
        );
        worktree.state = worktrees::State::Failed;
        worktree.prior_state = None;
        worktree.path_issue = Some(PathIssue::NonUtf8);
        worktree.prunable_reason = Some(String::new());
        worktree.canonical_path = None;
        worktree.file_id = None;
        worktree.failure = match failure(true) {
            Completion::Failed(error) => Some(error),
            Completion::Succeeded(_) => unreachable!(),
        };
        project.removed_at = Some(NOW + 3);
        terminal.state = terminals::State::Closed;
        terminal.closed_at = Some(NOW + 3);
        store
            .apply(&[
                Change::PutProject(&project),
                Change::PutWorktree(&worktree),
                Change::PutTerminal(&terminal),
            ])
            .unwrap();
    }

    let (_guard, mut store) = fixture.open();
    assert_eq!(store.project(&project.id).unwrap().as_ref(), Some(&project));
    assert_eq!(store.project("missing").unwrap(), None);
    assert!(store.projects(false).unwrap().is_empty());
    assert_eq!(store.projects(true).unwrap(), [project.clone()]);
    assert_eq!(
        store.worktree(&worktree.id).unwrap().as_ref(),
        Some(&worktree)
    );
    assert_eq!(store.worktrees(&project.id).unwrap(), [worktree.clone()]);
    assert!(store.worktrees("missing").unwrap().is_empty());
    assert_eq!(
        store.terminal(&terminal.id).unwrap().as_ref(),
        Some(&terminal)
    );
    assert!(
        store
            .terminals(Some(&project.id), false)
            .unwrap()
            .is_empty()
    );
    assert!(store.terminals(Some("missing"), true).unwrap().is_empty());
    assert_eq!(store.terminals(None, true).unwrap(), [terminal.clone()]);
    assert_eq!(
        store.generation(&terminal.id, 1).unwrap().as_ref(),
        Some(&generation)
    );
    assert_eq!(store.generation(&terminal.id, 2).unwrap(), None);
    assert_eq!(
        store.generations(Some(&terminal.id)).unwrap(),
        std::slice::from_ref(&generation)
    );
    assert_eq!(store.generations(None).unwrap(), [generation]);
    store
        .apply(&[Change::RemoveWorktree(&worktree.id)])
        .unwrap();
    terminal.worktree_id = None;
    assert_eq!(store.worktree(&worktree.id).unwrap(), None);
    assert_eq!(store.terminal(&terminal.id).unwrap(), Some(terminal));
}

#[test]
fn replacement_project_can_reconcile_a_main_worktree_at_the_same_path() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let mut original = fixture.project();
    let mut original_main = fixture.worktree(&original, None);
    original_main.path = original.path.clone();
    original_main.canonical_path = Some(original.canonical_path.clone());
    original_main.file_id = Some(original.file_id.clone());
    original_main.admin_dir = None;
    original_main.location = Location::Main;
    original_main.origin = Origin::Discovered;
    original_main.task = None;
    original_main.branch = original.default_branch.clone();
    original_main.base_commit = None;
    original_main.state = worktrees::State::Ready;
    original_main.prior_state = None;
    original_main.locked = None;
    store
        .apply(&[
            Change::PutProject(&original),
            Change::PutWorktree(&original_main),
        ])
        .unwrap();

    original.removed_at = Some(NOW + 1);
    store.apply(&[Change::PutProject(&original)]).unwrap();
    fs::rename(&original.path, fixture.root.path().join("old-clone")).unwrap();
    let mut replacement = fixture.project();
    replacement.id = "replacement-project".into();
    assert_eq!(replacement.canonical_path, original.canonical_path);
    let mut replacement_main = original_main.clone();
    replacement_main.id = "replacement-main".into();
    replacement_main.project_id = replacement.id.clone();
    replacement_main.file_id = Some(replacement.file_id.clone());
    store
        .apply(&[
            Change::PutProject(&replacement),
            Change::PutWorktree(&replacement_main),
        ])
        .expect("the replacement project can store its own main worktree");

    assert_eq!(
        store.projects(false).unwrap(),
        std::slice::from_ref(&replacement)
    );
    assert_eq!(store.worktrees(&original.id).unwrap(), [original_main]);
    assert_eq!(
        store.worktrees(&replacement.id).unwrap(),
        std::slice::from_ref(&replacement_main)
    );

    let mut duplicate = replacement_main;
    duplicate.id = "duplicate-main".into();
    assert!(matches!(
        store.apply(&[Change::PutWorktree(&duplicate)]),
        Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
            if error.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    ));
}

#[test]
fn replay_uses_original_scope_and_outcome_after_target_removal() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let operation = request(NOW, 1);
    let project = fixture.project();
    let worktree = fixture.worktree(&project, Some(operation.op_id));
    let mut phase = progress();
    assert_eq!(
        store.operation(operation.op_id, NOW).unwrap(),
        OperationLookup::Missing
    );
    assert_eq!(
        store
            .admit(
                &operation,
                &phase,
                NOW,
                &[Change::PutProject(&project), Change::PutWorktree(&worktree)]
            )
            .unwrap(),
        Admission::Admitted
    );
    let OperationLookup::Found(running) = store.operation(operation.op_id, NOW).unwrap() else {
        panic!("running receipt missing")
    };
    assert_eq!(running.request, operation);
    assert!(running.finished.is_none());
    assert_eq!(
        store
            .admit(
                &operation,
                &phase,
                NOW,
                &[Change::RemoveWorktree(&worktree.id)]
            )
            .unwrap(),
        Admission::Replay(running)
    );
    assert!(store.worktree(&worktree.id).unwrap().is_some());
    phase.phase = Some("removing".into());
    phase.trees.push(tree());
    phase.unit_kind = Some(UnitKind::Session);
    store
        .update_operation(operation.op_id, &phase, None, NOW + 1, &[])
        .unwrap();
    assert_eq!(store.operations_for_recovery().unwrap()[0].progress, phase);
    let completion = Completion::Succeeded(args(json!({"removed_path": worktree.path})));
    store
        .update_operation(
            operation.op_id,
            &phase,
            Some(&completion),
            NOW + 2,
            &[Change::RemoveWorktree(&worktree.id)],
        )
        .unwrap();
    assert_eq!(store.worktree(&worktree.id).unwrap(), None);
    assert!(store.operations_for_recovery().unwrap().is_empty());

    let Admission::Replay(receipt) = store.admit(&operation, &phase, NOW + 3, &[]).unwrap() else {
        panic!("finished receipt missing")
    };
    assert_eq!(receipt.request, operation);
    assert_eq!(receipt.finished, Some((NOW + 2, completion)));
    assert!(matches!(
        store.update_operation(operation.op_id, &phase, None, NOW + 4, &[]),
        Err(StoreError::OperationNotRunning(_))
    ));
}

#[test]
fn admitted_id_refuses_a_different_argument_hash_or_operation() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let operation = request(NOW, 1);
    let phase = progress();
    assert_eq!(
        store.admit(&operation, &phase, NOW, &[]).unwrap(),
        Admission::Admitted
    );
    let mut changed = operation.clone();
    changed.args_hash = hash_arguments(&args(json!({"worktree_id": "other"}))).unwrap();
    assert_eq!(
        store.admit(&changed, &phase, NOW + 1, &[]).unwrap(),
        Admission::Conflict
    );
    changed.args_hash = operation.args_hash;
    changed.op = "terminal.close".into();
    assert_eq!(
        store.admit(&changed, &phase, NOW + 1, &[]).unwrap(),
        Admission::Conflict
    );
}

#[test]
fn failed_entity_changes_roll_back_admission() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let operation = request(NOW, 1);
    let project = fixture.project();
    let mut worktree = fixture.worktree(&project, Some(operation.op_id));
    worktree.project_id = "absent".into();
    let phase = progress();
    let invalid_changes = [Change::PutProject(&project), Change::PutWorktree(&worktree)];
    assert!(
        store
            .admit(&operation, &phase, NOW, &invalid_changes)
            .is_err()
    );
    assert_eq!(
        store.operation(operation.op_id, NOW).unwrap(),
        OperationLookup::Missing
    );
    assert_eq!(store.project(&project.id).unwrap(), None);
}

#[test]
fn failed_entity_changes_roll_back_completion() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let operation = request(NOW, 1);
    let project = fixture.project();
    let mut worktree = fixture.worktree(&project, Some(operation.op_id));
    worktree.project_id = "absent".into();
    let phase = progress();
    let invalid_changes = [Change::PutProject(&project), Change::PutWorktree(&worktree)];
    assert_eq!(
        store.admit(&operation, &phase, NOW, &[]).unwrap(),
        Admission::Admitted
    );
    assert!(
        store
            .update_operation(
                operation.op_id,
                &phase,
                Some(&failure(true)),
                NOW + 1,
                &invalid_changes
            )
            .is_err()
    );
    assert_eq!(store.project(&project.id).unwrap(), None);
    assert!(
        store.operations_for_recovery().unwrap()[0]
            .finished
            .is_none()
    );
    assert!(
        store
            .update_operation(operation.op_id, &phase, Some(&failure(false)), NOW + 1, &[])
            .is_err()
    );
    store
        .update_operation(operation.op_id, &phase, Some(&failure(true)), NOW + 1, &[])
        .unwrap();
    let Admission::Replay(receipt) = store.admit(&operation, &phase, NOW + 2, &[]).unwrap() else {
        panic!("failed receipt missing")
    };
    assert_eq!(receipt.finished, Some((NOW + 1, failure(true))));
}

#[test]
fn two_callers_share_one_admission() {
    let fixture = Fixture::new();
    let (_guard, store) = fixture.open();
    let store = Arc::new(Mutex::new(store));
    let barrier = Arc::new(Barrier::new(2));
    let operation = request(NOW, 1);
    let results = std::thread::scope(|scope| {
        [0, 1]
            .map(|_| {
                let store = &store;
                let operation = &operation;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    store
                        .lock()
                        .unwrap()
                        .admit(operation, &progress(), NOW, &[])
                        .unwrap()
                })
            })
            .map(|worker| worker.join().unwrap())
    });
    assert!(matches!(
        results,
        [Admission::Admitted, Admission::Replay(_)] | [Admission::Replay(_), Admission::Admitted]
    ));
}

#[test]
fn operation_id_admission_checks_its_uuid7_timestamp_window() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let running = request(NOW - 28 * DAY, 1);
    let old = request(NOW - 28 * DAY - 1, 2);
    let future = request(NOW + DAY + 1, 3);
    let near_future = request(NOW + DAY, 4);
    let phase = progress();
    assert_eq!(
        store.admit(&old, &phase, NOW, &[]).unwrap(),
        Admission::Expired
    );
    assert_eq!(
        store.admit(&future, &phase, NOW, &[]).unwrap(),
        Admission::Future
    );
    assert!(matches!(
        store.operation(Uuid::nil(), NOW),
        Err(StoreError::InvalidOperationId)
    ));
    for operation in [&running, &near_future] {
        assert_eq!(
            store.admit(operation, &phase, NOW, &[]).unwrap(),
            Admission::Admitted
        );
    }
}

#[test]
fn stale_worktree_and_generation_updates_commit_after_receipt_retention() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let operation = request(NOW, 1);
    let phase = progress();
    let project = fixture.project();
    let mut worktree = fixture.worktree(&project, Some(operation.op_id));
    let terminal = terminal(&project, Some(&worktree));
    let mut generation = generation(&terminal, operation.op_id);
    assert_eq!(
        store
            .admit(
                &operation,
                &phase,
                NOW,
                &[
                    Change::PutProject(&project),
                    Change::PutWorktree(&worktree),
                    Change::PutTerminal(&terminal),
                    Change::PutGeneration(&generation),
                ],
            )
            .unwrap(),
        Admission::Admitted
    );
    assert_eq!(
        store.worktree(&worktree.id).unwrap().unwrap().created_op,
        worktree.created_op
    );
    assert_eq!(
        store.generation(&terminal.id, 1).unwrap().unwrap().op_id,
        generation.op_id
    );
    store
        .update_operation(operation.op_id, &phase, Some(&failure(true)), NOW, &[])
        .unwrap();
    assert_eq!(store.retain(NOW + 30 * DAY).unwrap().operations, 1);

    worktree.updated_at += 30 * DAY;
    generation.survivors = Survivors::None;
    let worktree_write = store.apply(&[Change::PutWorktree(&worktree)]);
    let generation_write = store.apply(&[Change::PutGeneration(&generation)]);
    assert!(
        worktree_write.is_ok() && generation_write.is_ok(),
        "updates after receipt retention failed: worktree {worktree_write:?}, generation {generation_write:?}"
    );
    worktree.created_op = None;
    generation.op_id = None;
    assert_eq!(store.worktree(&worktree.id).unwrap(), Some(worktree));
    assert_eq!(store.generation(&terminal.id, 1).unwrap(), Some(generation));
}

#[test]
fn clearing_survivors_requires_a_finished_receipt_and_allows_retries() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let operation = request(NOW, 1);
    let mut phase = progress();
    phase.survivors = Survivors::Possible;
    assert_eq!(
        store.admit(&operation, &phase, NOW, &[]).unwrap(),
        Admission::Admitted
    );
    let project = fixture.project();
    let changes = [Change::PutProject(&project)];
    let running = store.clear_operation_survivors(operation.op_id, &changes);
    let unknown = store.clear_operation_survivors(id(NOW, 2), &changes);
    assert!(
        matches!(running, Err(StoreError::OperationNotRunning(op_id)) if op_id == operation.op_id)
            && matches!(unknown, Err(StoreError::InvalidData(_))),
        "expected typed errors for running and unknown receipts: {running:?}, {unknown:?}"
    );
    assert_eq!(store.project(&project.id).unwrap(), None);

    store
        .update_operation(operation.op_id, &phase, Some(&failure(true)), NOW, &[])
        .unwrap();
    store
        .clear_operation_survivors(operation.op_id, &changes)
        .unwrap();
    assert_eq!(store.project(&project.id).unwrap().as_ref(), Some(&project));
    let mut replay = project.clone();
    replay.name = "Retry should not change the project".into();
    store
        .clear_operation_survivors(operation.op_id, &[Change::PutProject(&replay)])
        .unwrap();
    assert_eq!(store.project(&project.id).unwrap(), Some(project));
    assert!(store.operations_for_recovery().unwrap().is_empty());
}

#[test]
fn repeated_failed_migrations_prune_backups_but_keep_the_current_snapshot() {
    let fixture = Fixture::new();
    drop(fixture.open());
    let state = &fixture.platform.paths.dirs().state;
    let database = state.join("ade.sqlite3");
    let backups = state.join("backups");
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute_batch("PRAGMA user_version = 0; CREATE TABLE unknown_registry (id INTEGER);")
        .unwrap();
    // A clock correction can leave newer backup names than those from this run.
    let retained = (1..=5)
        .map(|day| {
            let path = backups.join(format!("ade-v0-999901{day:02}T000000.000000000Z.sqlite3"));
            fs::copy(&database, &path).unwrap();
            path
        })
        .collect::<Vec<_>>();

    for _ in 0..3 {
        let guard = fixture.platform.lifetime.acquire_instance().unwrap();
        let Err(StoreError::Open { status, cause, .. }) =
            Store::open(fixture.platform.paths.as_ref(), &guard)
        else {
            panic!("opening the unrecognized schema should fail");
        };
        assert!(matches!(
            *cause,
            StoreError::InvalidData("unsupported version 0 schema")
        ));
        assert_eq!(status.state, StoreState::MigrationFailed);
        assert_eq!(status.schema_version, Some(0));
        let mut expected = retained.clone();
        expected.push(status.last_backup.unwrap().into());
        expected.sort();
        let mut files = fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        files.sort();
        assert_eq!(files, expected);
    }
}

#[test]
fn expiry_and_retention_keep_only_live_records_and_survivor_evidence() {
    let fixture = Fixture::new();
    let (_guard, mut store) = fixture.open();
    let running = request(NOW, 1);
    let flagged = request(NOW, 2);
    let expired = request(NOW, 3);
    let mut phase = progress();
    for operation in [&running, &flagged, &expired] {
        assert_eq!(
            store.admit(operation, &phase, NOW, &[]).unwrap(),
            Admission::Admitted
        );
    }
    store
        .update_operation(expired.op_id, &phase, Some(&failure(true)), NOW, &[])
        .unwrap();

    let mut project = fixture.project();
    project.removed_at = Some(NOW);
    let mut terminal = terminal(&project, None);
    terminal.state = terminals::State::Closed;
    terminal.closed_at = Some(NOW);
    let mut generation = generation(&terminal, expired.op_id);
    phase.survivors = Survivors::Possible;
    phase.trees.push(tree());
    store
        .update_operation(
            flagged.op_id,
            &phase,
            Some(&failure(true)),
            NOW,
            &[
                Change::PutProject(&project),
                Change::PutTerminal(&terminal),
                Change::PutGeneration(&generation),
            ],
        )
        .unwrap();

    assert_eq!(
        store.retain(NOW + 30 * DAY - 1).unwrap(),
        Retention {
            operations: 0,
            terminals: 0
        }
    );
    assert_eq!(
        store.operation(flagged.op_id, NOW + 30 * DAY).unwrap(),
        OperationLookup::Expired
    );
    assert_eq!(
        store.operation(expired.op_id, NOW + 30 * DAY).unwrap(),
        OperationLookup::Expired
    );
    assert_eq!(
        store.retain(NOW + 90 * DAY).unwrap(),
        Retention {
            operations: 1,
            terminals: 0
        }
    );
    assert_eq!(
        store.operation(expired.op_id, NOW + 90 * DAY).unwrap(),
        OperationLookup::Expired
    );
    assert!(matches!(
        store.operation(running.op_id, NOW + 90 * DAY).unwrap(),
        OperationLookup::Found(_)
    ));
    let flagged_receipt = store
        .operations_for_recovery()
        .unwrap()
        .into_iter()
        .find(|record| record.request == flagged)
        .unwrap();
    assert_eq!(flagged_receipt.progress.trees, phase.trees);
    assert_eq!(
        store.generation(&terminal.id, 1).unwrap().unwrap().op_id,
        None
    );
    assert_eq!(store.terminals(None, true).unwrap(), [terminal.clone()]);
    generation.op_id = None;
    generation.survivors = Survivors::None;
    store
        .clear_operation_survivors(flagged.op_id, &[Change::PutGeneration(&generation)])
        .unwrap();
    assert_eq!(
        store.retain(NOW + 90 * DAY).unwrap(),
        Retention {
            operations: 1,
            terminals: 1
        }
    );
    assert!(store.generations(None).unwrap().is_empty());
    assert_eq!(store.project(&project.id).unwrap(), Some(project));
    assert_eq!(store.operations_for_recovery().unwrap().len(), 1);
}

/// An account row with only what the foreign keys of a move need.
fn account(db: &rusqlite::Connection, id: &str, home: &str) {
    db.execute(
        "INSERT INTO accounts (id, client, label, kind, overage, home_path, home_canonical, home_file_id,
           home_location, home_origin, is_default, projection, sign_in, created_at, updated_at)
         VALUES (?1, 'claude_code', ?1, 'subscription', 'none', ?2, ?2, ?1, 'elsewhere', 'adopted', 0,
           'none', '{}', 1, 1)",
        [id, home],
    )
    .unwrap();
}

fn running_move(state: MoveState, role_key: &str, at: Millis) -> MoveRecord {
    MoveRecord {
        move_id: Uuid::now_v7().to_string(),
        op_id: None,
        terminal_id: "terminal-id".into(),
        role_key: role_key.into(),
        has_role: false,
        generation: 1,
        client: AccountClient::ClaudeCode,
        from_account_id: "from".into(),
        to_account_id: "to".into(),
        trigger: MoveTrigger::Manual,
        evidence: None,
        vendor_session_id: "session".into(),
        state,
        outcome: None,
        lost: Vec::new(),
        carried: (state == MoveState::Verifying).then(|| {
            vec![CarriedFile {
                path: "/carried".into(),
                bytes: 8,
                sha256: "0".repeat(64),
            }]
        }),
        failure: None,
        created_at: at,
        updated_at: at,
        finished_at: None,
    }
}

#[test]
fn a_crash_settles_a_move_in_each_state_as_interrupted_and_keeps_the_binding() {
    let fixture = Fixture::new();
    let project = fixture.project();
    let mut tab = terminal(&project, None);
    tab.state = terminals::State::Exited;
    let (_guard, mut store) = fixture.open();
    let db = rusqlite::Connection::open(fixture.platform.paths.dirs().state.join("ade.sqlite3"))
        .unwrap();
    account(&db, "from", "/accounts/from");
    account(&db, "to", "/accounts/to");
    let binding = AccountBinding {
        account_id: "from".into(),
        client: AccountClient::ClaudeCode,
        resolved_by: ResolvedBy::Explicit,
    };
    store
        .apply(&[
            Change::PutProject(&project),
            Change::PutTerminal(&tab),
            Change::SetTerminalAccounts(&tab.id, std::slice::from_ref(&binding)),
        ])
        .unwrap();
    let states = [
        MoveState::WaitingTurnEnd,
        MoveState::Stopping,
        MoveState::Preparing,
        MoveState::Starting,
        MoveState::Verifying,
        MoveState::RollingBack,
    ];
    let moves: Vec<MoveRecord> = states
        .iter()
        .enumerate()
        .map(|(index, state)| running_move(*state, &format!("role-{index}"), NOW + index as Millis))
        .collect();
    let mut done = running_move(MoveState::Done, "role-done", NOW);
    done.outcome = Some(MoveOutcome::Moved);
    done.finished_at = Some(NOW + 1);
    for record in moves.iter().chain([&done]) {
        store.apply(&[Change::PutMove(record)]).unwrap();
    }
    // One per role while it runs: a second running move of a role is refused.
    let twin = running_move(MoveState::Starting, "role-0", NOW);
    assert!(store.apply(&[Change::PutMove(&twin)]).is_err());
    assert_eq!(store.running_moves().unwrap().len(), states.len());

    let settled = store.interrupt_moves(NOW + 100).unwrap();
    assert_eq!(settled.len(), states.len());
    assert!(store.running_moves().unwrap().is_empty());
    for (record, state) in moves.iter().zip(states) {
        let read = store.account_move(&record.move_id).unwrap().unwrap();
        assert_eq!(read.state, MoveState::Failed, "{state:?}");
        assert_eq!(read.outcome, None);
        assert_eq!(read.finished_at, Some(NOW + 100));
        let failure = read.failure.unwrap();
        assert_eq!(failure.code, "interrupted");
        assert_eq!(
            failure.details["phase"],
            serde_json::to_value(state).unwrap(),
            "{state:?}"
        );
        // What the move carried stays recorded: the prefix rule makes it harmless.
        assert_eq!(read.carried, record.carried);
    }
    // A finished move is left as it was.
    let finished = store.account_move(&done.move_id).unwrap().unwrap();
    assert_eq!(
        (finished.state, finished.outcome),
        (MoveState::Done, Some(MoveOutcome::Moved))
    );
    // The tab is lost with its old binding.
    assert_eq!(
        store.terminal(&tab.id).unwrap().unwrap().state,
        terminals::State::Lost
    );
    let kept: String = db
        .query_row(
            "SELECT account_id FROM terminal_accounts WHERE terminal_id = ?1",
            [&tab.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, binding.account_id);
    // A role can move again once its move has settled.
    store
        .apply(&[Change::PutMove(&running_move(
            MoveState::WaitingTurnEnd,
            "role-0",
            NOW + 200,
        ))])
        .unwrap();
    // Finished moves go 90 days after they finished.
    store.interrupt_moves(NOW + 300).unwrap();
    store.retain(NOW + 100 + 91 * DAY).unwrap();
    assert!(store.account_move(&done.move_id).unwrap().is_none());
    assert!(store.account_move(&moves[0].move_id).unwrap().is_none());
}
