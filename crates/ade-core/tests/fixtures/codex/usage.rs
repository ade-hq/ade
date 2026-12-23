use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use ade_core::{
    claude::{Generation, LaunchAccount, LaunchPlan, LaunchRequest},
    store::Store,
    wire::{
        accounts::{AccountKind, ResolvedBy},
        agents::{AdapterBoundBy, AdapterNote, AdapterSession, AdapterVerification},
    },
};
use ade_platform::{
    Environment, InstanceGuard, Platform,
    fake::{self, FakeConfig, FakeHandle},
};
use rusqlite::{Connection, params};

use crate::service_helpers::Core;

#[path = "usage_rollout.rs"]
mod rollout;
use rollout::{REPLACEMENT, SESSION, turns};

struct Ledger {
    _root: tempfile::TempDir,
    work: PathBuf,
    platform: Platform,
    machine: FakeHandle,
    db: Connection,
}

impl Ledger {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().canonicalize().unwrap();
        let (platform, machine) = fake::platform(FakeConfig::new(&work)).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
        drop((store, guard));
        db.execute(
            "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
             VALUES ('project','fixture','Fixture',?1,?1,'1:2',?1,'1:3','ok',1,1)",
            [work.to_str().unwrap()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
             VALUES ('role','project','worker','Worker','codex','never_started',1,1)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO terminals (id,project_id,cwd,cwd_canonical,shell_program,shell_args,env_names,cols,rows,state,generation,position,created_at,updated_at,role_id)
             VALUES ('tab','project',?1,?1,'codex','[]','[]',80,24,'running',1,0,1,1,'role')",
            [work.to_str().unwrap()],
        )
        .unwrap();
        Self {
            _root: root,
            work,
            platform,
            machine,
            db,
        }
    }

    fn store(&self) -> (Store, InstanceGuard) {
        let guard = self.platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(self.platform.paths.as_ref(), &guard).unwrap();
        (store, guard)
    }

    fn launch(
        &self,
        store: &mut Store,
        generation: u64,
        account_id: &str,
        resume: Option<&AdapterSession>,
    ) -> Generation {
        let n = i64::try_from(generation).unwrap();
        self.db
            .execute("UPDATE terminals SET generation=?1 WHERE id='tab'", [n])
            .unwrap();
        self.db.execute(
            "INSERT INTO generations (terminal_id,n,state,boot,unit_kind,cwd_canonical,core_instance,started_at)
             VALUES ('tab',?1,'running','fixture-boot','unknown',?2,'fixture-core',1)",
            params![n, self.work.to_str().unwrap()],
        ).unwrap();
        let account = LaunchAccount {
            account_id: account_id.into(),
            resolved_by: ResolvedBy::ClientDefault,
            kind: AccountKind::Subscription,
            program: self.work.join("codex"),
            home: Some(self.work.join(account_id)),
            client_version: Some("0.175.0".into()),
        };
        let plan = LaunchPlan::build_codex(
            LaunchRequest {
                terminal_id: "tab",
                role_id: "role",
                generation,
                cwd: &self.work,
                owner_home: &self.work,
                account: &account,
                resume,
                model: Some("launch-alias"),
                effort: None,
                prompt: None,
                title: "Worker",
                forwarder: &self.work.join("ade-core"),
                generation_dir: &self.work.join("gen"),
            },
            Environment::new(),
            10,
        )
        .unwrap();
        store.put_claude_plan("tab", &plan).unwrap();
        store.claude_generation("tab", generation).unwrap().unwrap()
    }

    fn file(&self, account: &str, name: &str) -> PathBuf {
        let path = rollout::path(&self.work.join(account), name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn boundary(&self, n: i64, path: &Path) -> u64 {
        let boundary: i64 = self.db.query_row(
            "SELECT boundary FROM adapter_cursors WHERE terminal_id='tab' AND generation=?1 AND path=?2",
            params![n, path.to_str().unwrap()],
            |row| row.get(0),
        ).unwrap();
        u64::try_from(boundary).unwrap()
    }

    fn buckets(&self) -> Vec<(i64, String, String)> {
        let mut query = self
            .db
            .prepare(
                "SELECT generation,session_id,account_id FROM usage_buckets
             WHERE client='codex' AND source='session_file' AND model='gpt-5.2'
               AND hour=1796896800000 AND input_tokens=18 AND cache_read_tokens=5
               AND cache_write_tokens=0 AND output_tokens=7 AND reasoning_tokens=2
               AND cost_usd_estimate IS NULL ORDER BY generation",
            )
            .unwrap();
        let buckets: Vec<_> = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            i64::try_from(buckets.len()).unwrap(),
            self.count("usage_buckets")
        );
        buckets
    }

    fn count(&self, table: &str) -> i64 {
        self.db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn interrupt_batch(&self) {
        self.db
            .execute_batch(
                "CREATE TRIGGER interrupt_usage BEFORE UPDATE OF read_bytes ON adapter_cursors
             BEGIN SELECT RAISE(ABORT, 'fixture interrupted batch'); END;",
            )
            .unwrap();
    }

    fn allow_batches(&self) {
        self.db
            .execute_batch("DROP TRIGGER interrupt_usage")
            .unwrap();
    }
}

// This boundary fixture starts at the durable state of an admitted SessionStart.
fn verify(state: &mut Generation, session_id: &str) {
    state.binding.session.id = Some(session_id.into());
    state.binding.session.bound_by = Some(AdapterBoundBy::Launch);
    state.binding.session.verification = AdapterVerification::Verified;
}

fn drain(store: &mut Store, state: &mut Generation) {
    store.sync_claude_usage("tab", state, true).unwrap();
}

fn append(file: &Path, data: &str) {
    fs::OpenOptions::new()
        .append(true)
        .open(file)
        .unwrap()
        .write_all(data.as_bytes())
        .unwrap();
}

#[test]
fn codex_usage_drains_before_resume_and_tracks_replacement() {
    let ledger = Ledger::new();
    let (mut store, _guard) = ledger.store();
    let (first, resumed) = turns();
    let file = ledger.file("source", "rollout-id-override");
    let replacement = ledger.file("target", "replacement-id-override");

    let mut state = ledger.launch(&mut store, 1, "source", None);
    fs::write(&file, first).unwrap();
    drain(&mut store, &mut state);
    assert_eq!(ledger.count("adapter_cursors"), 0);
    assert_eq!(ledger.count("usage_records"), 0);
    verify(&mut state, SESSION);

    ledger.interrupt_batch();
    assert!(store.sync_claude_usage("tab", &mut state, true).is_err());
    ledger.allow_batches();
    let mut next = ledger.launch(&mut store, 2, "source", Some(&state.binding.session));
    assert_eq!(ledger.boundary(2, &file), first.len() as u64);
    assert_eq!(ledger.buckets(), [(1, SESSION.into(), "source".into())]);
    verify(&mut next, SESSION);
    append(&file, resumed);
    drain(&mut store, &mut next);

    let mut state = ledger.launch(&mut store, 3, "target", None);
    verify(&mut state, REPLACEMENT);
    fs::write(&replacement, first.replace(SESSION, REPLACEMENT)).unwrap();
    append(&replacement, "{\"type\":\"token_usage_record\"}\n");
    drain(&mut store, &mut state);
    assert!(state.binding.notes.contains(&AdapterNote::UsageUnreadable));
    let mut next = ledger.launch(&mut store, 4, "target", Some(&state.binding.session));
    assert_eq!(
        ledger.boundary(4, &replacement),
        fs::metadata(&replacement).unwrap().len()
    );
    verify(&mut next, REPLACEMENT);
    append(&replacement, &resumed.replace(SESSION, REPLACEMENT));
    drain(&mut store, &mut next);
    assert!(!next.binding.notes.contains(&AdapterNote::UsageUnreadable));

    assert_eq!(ledger.count("usage_records"), 4);
    assert_eq!(
        ledger.buckets(),
        [
            (1, SESSION.into(), "source".into()),
            (2, SESSION.into(), "source".into()),
            (3, REPLACEMENT.into(), "target".into()),
            (4, REPLACEMENT.into(), "target".into()),
        ]
    );
}

#[test]
fn codex_usage_replays_the_interrupted_batch_after_core_restart() {
    let ledger = Ledger::new();
    let file = ledger.file("source", "rollout-id-override");
    super::seed_external_registration(
        &ledger.db,
        ledger.platform.paths.as_ref(),
        "source",
        ade_core::wire::agents::AccountClient::Codex,
        &ledger.work.join("source"),
    );
    let (first, resumed) = turns();
    {
        let (mut store, _guard) = ledger.store();
        let mut state = ledger.launch(&mut store, 1, "source", None);
        verify(&mut state, SESSION);
        fs::write(&file, first).unwrap();
        ledger.interrupt_batch();
        assert!(store.sync_claude_usage("tab", &mut state, true).is_err());
        assert_eq!(ledger.count("usage_records"), 0);
        assert_eq!(ledger.count("usage_buckets"), 0);
        let cursor: i64 = ledger
            .db
            .query_row("SELECT read_bytes FROM adapter_cursors", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(cursor, 0);
        ledger.allow_batches();
        append(&file, &resumed.replace("response-4", "response-unobserved"));
        // The old core releases its store with the generation still running on disk.
    }

    let mut core = Core::start(
        ledger.machine.another_instance(),
        ledger.machine.another_instance(),
    );
    let mut client = core.connect();
    core.greet(&mut *client);
    let status = core.wait_initialized(&mut *client);
    assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    assert_eq!(ledger.count("usage_records"), 1);
    assert_eq!(ledger.buckets(), [(1, SESSION.into(), "source".into())]);
    core.stop(&mut *client);

    let (mut store, _guard) = ledger.store();
    let old = store.claude_generation("tab", 1).unwrap().unwrap();
    assert!(old.binding.notes.contains(&AdapterNote::UsageUnreadable));
    let mut next = ledger.launch(&mut store, 2, "source", Some(&old.binding.session));
    assert_eq!(
        ledger.boundary(2, &file),
        fs::metadata(&file).unwrap().len()
    );
    verify(&mut next, SESSION);
    append(&file, resumed);
    drain(&mut store, &mut next);
    assert_eq!(ledger.count("usage_records"), 2);
    assert_eq!(
        ledger.buckets(),
        [
            (1, SESSION.into(), "source".into()),
            (2, SESSION.into(), "source".into())
        ]
    );
}

#[test]
fn codex_usage_recovers_a_previously_verified_range_after_core_restart() {
    let ledger = Ledger::new();
    let file = ledger.file("source", "rollout-id-override");
    super::seed_external_registration(
        &ledger.db,
        ledger.platform.paths.as_ref(),
        "source",
        ade_core::wire::agents::AccountClient::Codex,
        &ledger.work.join("source"),
    );
    let (first, resumed) = turns();
    {
        let (mut store, _guard) = ledger.store();
        let mut state = ledger.launch(&mut store, 1, "source", None);
        verify(&mut state, SESSION);
        fs::write(&file, first).unwrap();
        ledger.interrupt_batch();
        assert!(store.sync_claude_usage("tab", &mut state, true).is_err());
        assert_eq!(ledger.count("usage_records"), 0);
        let observed_end: i64 = ledger
            .db
            .query_row(
                "SELECT observed.value FROM generations g
             JOIN json_each(g.launch, '$.adapter.usage_ends') observed ON observed.key = ?1
             WHERE g.terminal_id = 'tab' AND g.n = 1",
                [file.to_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            u64::try_from(observed_end).unwrap(),
            fs::metadata(&file).unwrap().len()
        );

        // Persist the verification change from an in-CLI /new, which retains the old thread id.
        ledger
            .db
            .execute(
                "UPDATE generations SET launch = json_set(launch,
                    '$.adapter.binding.session.verification', 'unverified',
                    '$.adapter.binding.session.resumable', json('false'))
                 WHERE terminal_id = 'tab' AND n = 1",
                [],
            )
            .unwrap();
        ledger.allow_batches();
        append(&file, resumed);
    }

    let mut core = Core::start(
        ledger.machine.another_instance(),
        ledger.machine.another_instance(),
    );
    let mut client = core.connect();
    core.greet(&mut *client);
    let status = core.wait_initialized(&mut *client);
    assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    assert_eq!(ledger.count("usage_records"), 1);
    assert_eq!(ledger.buckets(), [(1, SESSION.into(), "source".into())]);
    core.stop(&mut *client);
}

#[test]
fn codex_usage_waits_for_the_first_rollout() {
    let ledger = Ledger::new();
    let file = ledger.file("source", "rollout-id-override");
    let (mut store, _guard) = ledger.store();
    let mut state = ledger.launch(&mut store, 1, "source", None);
    verify(&mut state, SESSION);
    store.sync_claude_usage("tab", &mut state, false).unwrap();
    assert!(!state.binding.notes.contains(&AdapterNote::UsageUnreadable));
    assert_eq!(ledger.count("adapter_cursors"), 0);

    let (first, _) = turns();
    fs::write(&file, first).unwrap();
    drain(&mut store, &mut state);
    assert_eq!(ledger.count("usage_records"), 1);
    assert!(!state.binding.notes.contains(&AdapterNote::UsageUnreadable));

    fs::remove_file(file).unwrap();
    store.sync_claude_usage("tab", &mut state, false).unwrap();
    assert!(state.binding.notes.contains(&AdapterNote::UsageUnreadable));
}

#[test]
fn codex_usage_deduplicates_a_carried_response_across_homes() {
    let ledger = Ledger::new();
    let (mut store, _guard) = ledger.store();
    let (first, resumed) = turns();
    let source = ledger.file("source", "original");
    let target = ledger.file("target", "carried");
    let mut state = ledger.launch(&mut store, 1, "source", None);
    verify(&mut state, SESSION);
    fs::write(&source, first).unwrap();
    drain(&mut store, &mut state);

    fs::copy(&source, &target).unwrap();
    append(
        &target,
        &resumed.replace("response-4", "response-before-target-spawn"),
    );
    let mut next = ledger.launch(&mut store, 2, "target", Some(&state.binding.session));
    let boundary = fs::metadata(&target).unwrap().len();
    assert_eq!(ledger.boundary(2, &target), boundary);
    verify(&mut next, SESSION);
    append(&target, first.split_inclusive('\n').nth(2).unwrap());
    store.sync_claude_usage("tab", &mut next, false).unwrap();
    assert_eq!(ledger.count("usage_records"), 1);
    let stored: i64 = ledger
        .db
        .query_row(
            "SELECT read_bytes FROM adapter_cursors WHERE terminal_id='tab' AND generation=2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(u64::try_from(stored).unwrap(), boundary);
    append(&target, resumed);
    drain(&mut store, &mut next);

    assert_eq!(ledger.count("usage_records"), 2);
    let ids: String = ledger.db.query_row(
        "SELECT group_concat(record_id, ',') FROM (
           SELECT record_id FROM usage_records WHERE client='codex' AND session_id=?1 ORDER BY record_id
         )",
        [SESSION], |row| row.get(0),
    ).unwrap();
    assert_eq!(ids, "response-1,response-4");
    assert_eq!(
        ledger.buckets(),
        [
            (1, SESSION.into(), "source".into()),
            (2, SESSION.into(), "target".into())
        ]
    );
}
