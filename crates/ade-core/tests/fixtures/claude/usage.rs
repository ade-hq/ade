use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

use ade_core::{
    claude::{Generation, LaunchAccount, LaunchPlan, LaunchRequest},
    store::Store,
    wire::agents::{AdapterNote, AdapterReportSource, AdapterSession, ReportArgs},
};
use ade_platform::{
    Environment, InstanceGuard, Platform,
    fake::{self, FakeConfig, FakeHandle},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::service_helpers::Core;

const ROLE: &str = "01a254bc-f780-7002-8002-5eed00000002";
const TERMINAL: &str = "01a254bc-f780-7001-8001-5eed00000001";

type Usage = (i64, i64, i64, i64, i64);

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    transcripts: PathBuf,
    platform: Platform,
    machine: FakeHandle,
    db: Connection,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (platform, machine) = fake::platform(FakeConfig::new(&root)).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let _store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let db = Connection::open(platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
        let root_text = root.to_str().unwrap();
        db.execute("INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
            VALUES ('p','demo','Demo',?1,?1,'1:2',?1,'1:3','ok',1,1)", [root_text]).unwrap();
        db.execute(
            "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
             VALUES (?1,'p','agent','Agent','claude_code','never_started',1,1)",
            [ROLE],
        )
        .unwrap();
        db.execute("INSERT INTO terminals (id,project_id,cwd,cwd_canonical,shell_program,shell_args,env_names,cols,rows,state,generation,position,created_at,updated_at,role_id)
            VALUES (?1,'p',?2,?2,'claude','[]','[]',80,24,'running',1,0,1,1,?3)", params![TERMINAL,root_text,ROLE]).unwrap();
        let transcripts = root.join(".claude/projects/custom-project-name");
        fs::create_dir_all(&transcripts).unwrap();
        Self {
            _dir: dir,
            root,
            transcripts,
            platform,
            machine,
            db,
        }
    }

    fn store(&self) -> (Store, InstanceGuard) {
        let guard = self.platform.lifetime.acquire_instance().unwrap();
        (
            Store::open(self.platform.paths.as_ref(), &guard).unwrap(),
            guard,
        )
    }

    fn register_launch_home(&self) {
        super::seed_external_registration(
            &self.db,
            self.platform.paths.as_ref(),
            "01a254bc-f780-7003-8003-5eed00000003",
            ade_core::wire::agents::AccountClient::ClaudeCode,
            &self.root.join(".claude"),
        );
    }

    fn with_symlinked_projects() -> Option<Self> {
        if std::env::consts::OS != "linux" {
            ade_platform::fixture_fs::left_out(
                "the Claude usage fixture needs native symlink setup",
            );
            return None;
        }
        let fixture = Self::new();
        let projects = fixture.transcripts.parent().unwrap();
        let shared_projects = fixture.root.join("shared-projects");
        fs::rename(projects, &shared_projects).unwrap();
        assert!(
            Command::new("ln")
                .arg("-s")
                .arg(shared_projects)
                .arg(projects)
                .status()
                .unwrap()
                .success()
        );
        Some(fixture)
    }

    fn launch(
        &self,
        store: &mut Store,
        generation: u64,
        resume: Option<&AdapterSession>,
    ) -> Generation {
        self.launch_from(
            store,
            generation,
            resume,
            None,
            "01a254bc-f780-7003-8003-5eed00000003",
        )
    }

    fn launch_from(
        &self,
        store: &mut Store,
        generation: u64,
        resume: Option<&AdapterSession>,
        home: Option<PathBuf>,
        account_id: &str,
    ) -> Generation {
        let generation_sql = i64::try_from(generation).unwrap();
        self.db
            .execute(
                "UPDATE terminals SET generation = ?2 WHERE id = ?1",
                params![TERMINAL, generation_sql],
            )
            .unwrap();
        self.db.execute("INSERT INTO generations (terminal_id,n,state,boot,unit_kind,cwd_canonical,core_instance,started_at)
            VALUES (?1,?2,'running','known','unknown',?3,'instance',1)", params![TERMINAL,generation_sql,self.root.to_str()]).unwrap();
        let account = LaunchAccount {
            account_id: account_id.into(),
            resolved_by: ade_core::wire::accounts::ResolvedBy::ClientDefault,
            kind: ade_core::wire::accounts::AccountKind::Subscription,
            program: self.root.join("claude"),
            home,
            client_version: Some("2.1.341".into()),
        };
        let plan = LaunchPlan::build(
            LaunchRequest {
                terminal_id: TERMINAL,
                role_id: ROLE,
                generation,
                cwd: &self.root,
                owner_home: &self.root,
                account: &account,
                resume,
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: &self.root.join("ade-core"),
                generation_dir: &self.root.join("gen"),
            },
            Environment::new(),
            10,
        )
        .unwrap();
        store.put_claude_plan(TERMINAL, &plan).unwrap();
        store
            .claude_generation(TERMINAL, generation)
            .unwrap()
            .unwrap()
    }

    fn verify(&self, state: &mut Generation, resume: bool) -> PathBuf {
        let id = state.binding.session.id.as_deref().unwrap();
        let transcript = self.transcripts.join(format!("{id}.jsonl"));
        self.verify_path(state, resume, &transcript);
        transcript
    }

    fn verify_path(&self, state: &mut Generation, resume: bool, transcript: &Path) {
        let id = state.binding.session.id.as_deref().unwrap();
        let payload = json!({"session_id":id,"transcript_path":transcript,"source":if resume {"resume"} else {"startup"}});
        report(state, "SessionStart", payload, 12);
    }

    fn end(&self, mut state: Generation) {
        state.end(20);
        self.db.execute("UPDATE generations SET launch=json_set(launch,'$.adapter',json(?3)),state='ended',ended_at=20,end_reason='exited' WHERE terminal_id=?1 AND n=?2", params![TERMINAL,i64::try_from(state.generation).unwrap(),serde_json::to_string(&state).unwrap()]).unwrap();
    }

    fn totals(&self) -> Vec<Usage> {
        self.db.prepare("SELECT generation,input_tokens,cache_read_tokens,cache_write_tokens,output_tokens FROM usage_buckets ORDER BY generation").unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))).unwrap()
            .collect::<rusqlite::Result<_>>().unwrap()
    }
}

fn report(state: &mut Generation, event: &str, payload: Value, at: i64) {
    assert!(state.report(
        &ReportArgs {
            terminal_id: TERMINAL.into(),
            generation: state.generation,
            source: AdapterReportSource::ClaudeHook,
            event: Some(event.into()),
            payload_bytes: payload.to_string().len() as u64,
            host: None,
            payload: payload.as_object().unwrap().clone(),
            truncated: false,
        },
        at,
    ));
}

#[test]
fn symlinked_projects_count_startup_and_subagent_usage_across_resume() {
    let Some(fixture) = Fixture::with_symlinked_projects() else {
        return;
    };
    let (mut store, _guard) = fixture.store();
    let mut first = fixture.launch(&mut store, 1, None);
    let transcript = fixture.verify(&mut first, false);
    let subagents = transcript.with_extension("").join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    let subagent = subagents.join("agent-fixture.jsonl");
    append(&transcript, row("before-resume", 11));
    append(&subagent, row("subagent-before-resume", 7));
    store.sync_claude_usage(TERMINAL, &mut first, true).unwrap();
    assert_eq!(
        fixture.totals(),
        [(1, 18, 8, 6, 10)],
        "startup did not read the linked main and subagent paths"
    );
    assert!(first.binding.session.resumable);
    assert!(!first.binding.notes.contains(&AdapterNote::UsageUnreadable));
    let session = first.binding.session.clone();
    fixture.end(first);

    let mut resumed = fixture.launch(&mut store, 2, Some(&session));
    fixture.verify_path(&mut resumed, true, &transcript.canonicalize().unwrap());
    for path in [&transcript, &subagent] {
        let boundary = fixture.db.query_row(
            "SELECT boundary FROM adapter_cursors WHERE terminal_id=?1 AND generation=2 AND path=?2",
            params![TERMINAL, path.to_str().unwrap()],
            |row| row.get::<_, i64>(0),
        ).unwrap();
        assert_eq!(
            u64::try_from(boundary).unwrap(),
            fs::metadata(path).unwrap().len()
        );
    }
    append(&transcript, row("after-resume", 19));
    append(&subagent, row("subagent-after-resume", 13));
    store
        .sync_claude_usage(TERMINAL, &mut resumed, true)
        .unwrap();
    assert_eq!(fixture.totals(), [(1, 18, 8, 6, 10), (2, 32, 8, 6, 10)]);
    assert!(resumed.binding.session.resumable);
    assert!(
        !resumed
            .binding
            .notes
            .contains(&AdapterNote::UsageUnreadable)
    );
}

#[test]
fn clear_reads_the_new_transcript_under_the_linked_projects_directory() {
    let Some(fixture) = Fixture::with_symlinked_projects() else {
        return;
    };
    let (mut store, _guard) = fixture.store();
    let mut state = fixture.launch(&mut store, 1, None);
    fixture.verify(&mut state, false);
    let end = json!({"session_id":state.binding.session.id,"reason":"clear"});
    report(&mut state, "SessionEnd", end, 12);
    let id = uuid::Uuid::now_v7().to_string();
    let transcript = fixture.transcripts.join(format!("{id}.jsonl"));
    let subagents = transcript.with_extension("").join("subagents");
    fs::create_dir_all(&subagents).unwrap();
    append(&transcript, row("after-clear", 11));
    append(
        &subagents.join("agent-after-clear.jsonl"),
        row("subagent-after-clear", 7),
    );
    let start = json!({"session_id":id,"source":"clear","transcript_path":transcript});
    report(&mut state, "SessionStart", start, 13);
    store.sync_claude_usage(TERMINAL, &mut state, true).unwrap();
    assert_eq!(
        fixture.totals(),
        [(1, 18, 8, 6, 10)],
        "clear did not read the linked main and subagent paths"
    );
    assert!(state.binding.session.resumable);
    assert!(!state.binding.notes.contains(&AdapterNote::UsageUnreadable));
}

pub(super) fn row(id: &str, input: u32) -> Value {
    let mut record: Value = serde_json::from_str(include_str!("recorded-response.json")).unwrap();
    record["message"]["id"] = json!(id);
    record["message"]["usage"]["input_tokens"] = json!(input);
    record
}

pub(super) fn append(path: &Path, record: Value) {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap();
    writeln!(file, "{record}").unwrap();
}

#[test]
fn a_failed_batch_rolls_back_and_startup_drains_it_before_resume() {
    let fixture = Fixture::new();
    fixture.register_launch_home();
    let transcript;
    {
        let (mut store, _guard) = fixture.store();
        let mut state = fixture.launch(&mut store, 1, None);
        transcript = fixture.verify(&mut state, false);
        append(&transcript, row("unfinished-batch", 11));
        append(&transcript, row("unfinished-batch", 11));
        fixture
            .db
            .execute_batch(
                "CREATE TRIGGER fail_cursor_advance BEFORE UPDATE OF read_bytes ON adapter_cursors
             BEGIN SELECT RAISE(ABORT, 'fixture interrupted batch'); END;",
            )
            .unwrap();
        assert!(store.sync_claude_usage(TERMINAL, &mut state, true).is_err());
        let counts: (i64, i64, i64) = fixture
            .db
            .query_row(
                "SELECT (SELECT count(*) FROM usage_records), (SELECT count(*) FROM usage_buckets),
                    (SELECT read_bytes FROM adapter_cursors)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            counts,
            (0, 0, 0),
            "the interrupted batch left partial writes"
        );
        fixture
            .db
            .execute_batch("DROP TRIGGER fail_cursor_advance")
            .unwrap();
        // Leave the generation running on disk as an abrupt exit would.
    }
    let mut core = Core::start(
        fixture.machine.another_instance(),
        fixture.machine.another_instance(),
    );
    let mut client = core.connect();
    core.greet(&mut *client);
    let status = core.wait_initialized(&mut *client);
    assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    assert_eq!(
        fixture.totals(),
        [(1, 11, 4, 3, 5)],
        "startup did not settle the old batch once"
    );
    core.stop(&mut *client);

    let (mut store, _guard) = fixture.store();
    let old = store.claude_generation(TERMINAL, 1).unwrap().unwrap();
    let mut resumed = fixture.launch(&mut store, 2, Some(&old.binding.session));
    assert_eq!(fixture.verify(&mut resumed, true), transcript);
    append(&transcript, row("unfinished-batch", 11));
    append(&transcript, row("after-resume", 19));
    store
        .sync_claude_usage(TERMINAL, &mut resumed, true)
        .unwrap();
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5), (2, 19, 4, 3, 5)]);
}

#[test]
fn carried_transcript_keeps_the_original_bucket_account() {
    let fixture = Fixture::new();
    let (mut store, _guard) = fixture.store();
    let mut state = fixture.launch(&mut store, 1, None);
    let transcript = fixture.verify(&mut state, false);
    append(&transcript, row("carried", 11));
    store.sync_claude_usage(TERMINAL, &mut state, true).unwrap();
    let binding = state.binding.session.clone();
    fixture.end(state);

    let new_home = fixture.root.join("carried-home");
    let new_project = new_home.join("projects/fixture");
    fs::create_dir_all(&new_project).unwrap();
    let carried = new_project.join(transcript.file_name().unwrap());
    fs::copy(transcript, &carried).unwrap();
    let new_account = "01a254bc-f780-7004-8004-5eed00000004";
    let mut resumed =
        fixture.launch_from(&mut store, 2, Some(&binding), Some(new_home), new_account);
    fixture.verify_path(&mut resumed, true, &carried);
    append(&carried, row("carried", 11));
    append(&carried, row("new-home", 19));
    store
        .sync_claude_usage(TERMINAL, &mut resumed, true)
        .unwrap();
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5), (2, 19, 4, 3, 5)]);
    let accounts = fixture
        .db
        .prepare("SELECT account_id FROM usage_buckets ORDER BY generation")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        accounts,
        ["01a254bc-f780-7003-8003-5eed00000003", new_account]
    );
}

#[test]
fn retention_prunes_usage_after_400_days_even_when_the_tab_history_is_gone() {
    const DAY_MS: i64 = 86_400_000;
    let fixture = Fixture::new();
    let cutoff = 1_750_000_000_000_i64.div_euclid(DAY_MS) * DAY_MS;
    let now = cutoff + 400 * DAY_MS;
    fixture
        .db
        .execute(
            "UPDATE terminals SET state='closed', closed_at=?2 WHERE id=?1",
            params![TERMINAL, now - 91 * DAY_MS],
        )
        .unwrap();
    for (id, at) in [
        ("old", cutoff - DAY_MS),
        ("keep", cutoff),
        ("new", cutoff + DAY_MS),
    ] {
        fixture
            .db
            .execute(
                "INSERT INTO usage_records VALUES ('claude_code','fixture-session',?1,?2)",
                params![id, at],
            )
            .unwrap();
        fixture
            .db
            .execute(
                "INSERT INTO usage_buckets (terminal_id,generation,hour,project_id,role_id,client,
                input_tokens,cache_read_tokens,cache_write_tokens,output_tokens,source)
             VALUES (?1,1,?2,'p',?3,'claude_code',1,0,0,0,'transcript')",
                params![TERMINAL, at, ROLE],
            )
            .unwrap();
    }
    let (mut store, _guard) = fixture.store();
    assert_eq!(store.retain(now).unwrap().terminals, 1);
    let hours = fixture
        .db
        .prepare("SELECT hour FROM usage_buckets ORDER BY hour")
        .unwrap()
        .query_map([], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let ids = fixture
        .db
        .prepare("SELECT record_id FROM usage_records ORDER BY counted_at")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        (hours, ids),
        (
            vec![cutoff, cutoff + DAY_MS],
            vec!["keep".to_owned(), "new".to_owned()]
        ),
        "usage buckets and records must expire together at their respective 400-day cutoffs"
    );
}

#[test]
fn usage_drains_old_generations_and_deduplicates_responses_across_resumes() {
    let fixture = Fixture::new();
    let (mut store, _guard) = fixture.store();
    let mut previous = None;
    for generation in 1..=4 {
        let resume = generation % 2 == 0;
        let mut state =
            fixture.launch(&mut store, generation, previous.as_ref().filter(|_| resume));
        let transcript = fixture.verify(&mut state, resume);
        let subagents = transcript.with_extension("").join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let agent = subagents.join("agent-fixture.jsonl");
        append(&transcript, row("older-response", 10));
        if resume {
            append(&transcript, row("resume-response", 20));
            append(&agent, row("subagent-resume", 11));
        } else {
            append(&transcript, row("older-response", 10));
            append(&agent, row("subagent-new", 7));
        }
        // The main and subagent transcripts share the session's dedup identity.
        append(&agent, row("older-response", 10));
        if resume {
            store.sync_claude_usage(TERMINAL, &mut state, true).unwrap();
        } else {
            // Preserve an observed range but make it unreadable until the next launch's drain.
            let valid = fs::read(&agent).unwrap();
            let mut blocked = valid.clone();
            blocked[0] = b'!';
            fs::write(&agent, blocked).unwrap();
            store.sync_claude_usage(TERMINAL, &mut state, true).unwrap();
            fs::write(&agent, valid).unwrap();
        }
        previous = Some(state.binding.session.clone());
        fixture.end(state);
    }
    assert_eq!(
        fixture.totals(),
        [
            (1, 17, 8, 6, 10),
            (2, 31, 8, 6, 10),
            (3, 17, 8, 6, 10),
            (4, 31, 8, 6, 10)
        ]
    );
}

#[test]
fn recovery_retries_only_unfinished_bytes_observed_before_end() {
    let fixture = Fixture::new();
    fixture.register_launch_home();
    {
        let (mut store, _guard) = fixture.store();
        let mut interrupted = fixture.launch(&mut store, 1, None);
        let transcript = fixture.verify(&mut interrupted, false);
        let valid = format!("{}\n", row("interrupted", 11)).into_bytes();
        let mut blocked = valid.clone();
        blocked[0] = b'!';
        fs::write(&transcript, blocked).unwrap();
        store
            .sync_claude_usage(TERMINAL, &mut interrupted, true)
            .unwrap();
        fixture.end(interrupted);
        fs::write(&transcript, valid).unwrap();
        append(&transcript, row("after-end", 700));

        let mut finished = fixture.launch(&mut store, 2, None);
        let removed = fixture.verify(&mut finished, false);
        append(&removed, row("finished", 19));
        store
            .sync_claude_usage(TERMINAL, &mut finished, true)
            .unwrap();
        fixture.end(finished);
        fs::remove_file(removed).unwrap();
    }
    let mut core = Core::start(
        fixture.machine.another_instance(),
        fixture.machine.another_instance(),
    );
    let mut client = core.connect();
    core.greet(&mut *client);
    let status = core.wait_initialized(&mut *client);
    assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    core.stop(&mut *client);
    let (store, _guard) = fixture.store();
    let unreadable = [1, 2].map(|generation| {
        let state = store
            .claude_generation(TERMINAL, generation)
            .unwrap()
            .unwrap();
        state.binding.notes.contains(&AdapterNote::UsageUnreadable)
    });
    assert_eq!(
        (fixture.totals(), unreadable),
        (vec![(1, 11, 4, 3, 5), (2, 19, 4, 3, 5)], [false, false])
    );
}

#[test]
fn recovery_marks_the_unobserved_tail_of_a_lost_generation() {
    let fixture = Fixture::new();
    fixture.register_launch_home();
    {
        let (mut store, _guard) = fixture.store();
        let mut state = fixture.launch(&mut store, 1, None);
        let transcript = fixture.verify(&mut state, false);
        append(&transcript, row("observed", 11));
        store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .unwrap();
        append(&transcript, row("unobserved", 700));
        // The PTY generation is still recorded as running when the core reopens the store.
    }
    let mut core = Core::start(
        fixture.machine.another_instance(),
        fixture.machine.another_instance(),
    );
    let mut client = core.connect();
    core.greet(&mut *client);
    let status = core.wait_initialized(&mut *client);
    assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    core.stop(&mut *client);

    let (mut store, _guard) = fixture.store();
    let lost = store.claude_generation(TERMINAL, 1).unwrap().unwrap();
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5)]);
    assert!(
        lost.binding.notes.contains(&AdapterNote::UsageUnreadable),
        "the reported total hid an unobserved tail after a core crash"
    );
    fixture.launch(&mut store, 2, Some(&lost.binding.session));
    let old = store.claude_generation(TERMINAL, 1).unwrap().unwrap();
    assert!(old.binding.notes.contains(&AdapterNote::UsageUnreadable));
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5)]);
}

#[test]
fn the_session_start_path_selects_the_transcript_before_a_cursor_exists() {
    let fixture = Fixture::new();
    let (mut store, _guard) = fixture.store();
    let mut state = fixture.launch(&mut store, 1, None);
    let transcript = fixture.verify(&mut state, false);
    let elsewhere = fixture.transcripts.with_file_name("another-project");
    fs::create_dir_all(&elsewhere).unwrap();
    append(
        &elsewhere.join(transcript.file_name().unwrap()),
        row("decoy", 700),
    );
    store
        .sync_claude_usage(TERMINAL, &mut state, false)
        .unwrap();
    assert!(
        fixture.totals().is_empty(),
        "read a file absent from SessionStart"
    );
    assert!(!state.binding.session.resumable);
    append(&transcript, row("confirmed", 11));
    store
        .sync_claude_usage(TERMINAL, &mut state, false)
        .unwrap();
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5)]);
    assert!(state.binding.session.resumable);

    fixture.end(state);
    let mut outside = fixture.launch(&mut store, 2, None);
    let external = fixture.root.join(format!(
        "{}.jsonl",
        outside.binding.session.id.as_deref().unwrap()
    ));
    fixture.verify_path(&mut outside, false, &external);
    append(&external, row("outside-projects", 800));
    store
        .sync_claude_usage(TERMINAL, &mut outside, false)
        .unwrap();
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5)]);
    assert!(!outside.binding.session.resumable);
    assert!(
        outside
            .binding
            .notes
            .contains(&AdapterNote::UsageUnreadable),
        "an out-of-home transcript must report unreadable usage"
    );
}

#[test]
fn a_known_transcript_is_read_from_its_cursor_path() {
    let fixture = Fixture::new();
    let (mut store, _guard) = fixture.store();
    let mut state = fixture.launch(&mut store, 1, None);
    let transcript = fixture.verify(&mut state, false);
    append(&transcript, row("first", 10));
    store
        .sync_claude_usage(TERMINAL, &mut state, false)
        .unwrap();
    let elsewhere = fixture.transcripts.with_file_name("another-project");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::copy(&transcript, elsewhere.join(transcript.file_name().unwrap())).unwrap();
    append(&transcript, row("next", 20));
    store
        .sync_claude_usage(TERMINAL, &mut state, false)
        .unwrap();
    assert_eq!(fixture.totals(), [(1, 30, 8, 6, 10)]);
    assert!(!state.binding.notes.contains(&AdapterNote::UsageUnreadable));
}

#[test]
fn a_new_launch_that_exits_without_input_keeps_the_previous_binding() {
    let fixture = Fixture::new();
    let (mut store, _guard) = fixture.store();
    let mut first = fixture.launch(&mut store, 1, None);
    let transcript = fixture.verify(&mut first, false);
    append(&transcript, row("first", 10));
    store.sync_claude_usage(TERMINAL, &mut first, true).unwrap();
    let expected = first.binding.session.clone();
    fixture.end(first);

    let mut failed = fixture.launch(&mut store, 2, None);
    assert_ne!(failed.binding.session.id, expected.id);
    failed.end(21);
    assert_eq!(failed.binding.session, expected);
    assert!(!failed.binding.notes.contains(&AdapterNote::ResumeFailed));
}

#[test]
fn clear_reads_usage_from_the_reported_transition_transcript() {
    let fixture = Fixture::new();
    let (mut store, _guard) = fixture.store();
    let mut state = fixture.launch(&mut store, 1, None);
    let original = fixture.verify(&mut state, false);
    append(&original, row("before-clear", 10));
    store
        .sync_claude_usage(TERMINAL, &mut state, false)
        .unwrap();

    let payload = json!({"session_id":state.binding.session.id,"reason":"clear"});
    assert!(state.report(
        &ReportArgs {
            terminal_id: TERMINAL.into(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some("SessionEnd".into()),
            payload_bytes: payload.to_string().len() as u64,
            host: None,
            payload: payload.as_object().unwrap().clone(),
            truncated: false,
        },
        12
    ));

    let id = uuid::Uuid::now_v7().to_string();
    let selected = fixture.transcripts.parent().unwrap().join("other-project");
    fs::create_dir_all(&selected).unwrap();
    let transcript = selected.join(format!("{id}.jsonl"));
    append(&transcript, row("after-clear", 11));
    // An ID search alone cannot choose the reported path.
    append(
        &fixture.transcripts.join(format!("{id}.jsonl")),
        row("wrong-project", 700),
    );
    let payload = json!({"session_id":id,"source":"clear","transcript_path":transcript});
    assert!(state.report(
        &ReportArgs {
            terminal_id: TERMINAL.into(),
            generation: 1,
            source: AdapterReportSource::ClaudeHook,
            event: Some("SessionStart".into()),
            payload_bytes: payload.to_string().len() as u64,
            host: None,
            payload: payload.as_object().unwrap().clone(),
            truncated: false,
        },
        13
    ));
    store.sync_claude_usage(TERMINAL, &mut state, true).unwrap();
    let mut totals = fixture.totals();
    totals.sort_unstable();
    assert_eq!(totals, vec![(1, 10, 4, 3, 5), (1, 11, 4, 3, 5)]);
}

#[test]
fn a_lost_transcript_tail_does_not_leave_usage_unreadable_after_a_crash() {
    let fixture = Fixture::new();
    fixture.register_launch_home();
    let cursor = || -> i64 {
        fixture
            .db
            .query_row(
                "SELECT read_bytes FROM adapter_cursors WHERE terminal_id=?1 AND generation=1",
                [TERMINAL],
                |row| row.get(0),
            )
            .unwrap()
    };
    let transcript;
    let counted;
    {
        let (mut store, _guard) = fixture.store();
        let mut state = fixture.launch(&mut store, 1, None);
        transcript = fixture.verify(&mut state, false);
        append(&transcript, row("counted", 11));
        store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .unwrap();
        counted = fs::metadata(&transcript).unwrap().len();
        assert_eq!(cursor(), i64::try_from(counted).unwrap());

        // Lines that hold no usage: the observed length is stored at once and
        // the cursor waits for the first tick without growth.
        for _ in 0..3 {
            append(&transcript, json!({"type":"user","message":{}}));
        }
        let grown = i64::try_from(fs::metadata(&transcript).unwrap().len()).unwrap();
        store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .unwrap();
        assert_eq!(cursor(), i64::try_from(counted).unwrap());
        store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .unwrap();
        assert_eq!(cursor(), grown, "the quiet tick did not store the cursor");
        // The core stops here with the generation still recorded as running.
    }
    // The vendor's unflushed tail is gone when the core comes back.
    fs::OpenOptions::new()
        .write(true)
        .open(&transcript)
        .unwrap()
        .set_len(counted)
        .unwrap();
    let mut core = Core::start(
        fixture.machine.another_instance(),
        fixture.machine.another_instance(),
    );
    let mut client = core.connect();
    core.greet(&mut *client);
    let status = core.wait_initialized(&mut *client);
    assert_eq!(status["result"]["core"]["state"], "ready", "{status}");
    core.stop(&mut *client);

    let (store, _guard) = fixture.store();
    let lost = store.claude_generation(TERMINAL, 1).unwrap().unwrap();
    assert!(
        !lost.binding.notes.contains(&AdapterNote::UsageUnreadable),
        "a tail the core had already read left a lasting usage warning"
    );
    assert_eq!(fixture.totals(), [(1, 11, 4, 3, 5)]);
}
