//! Moving a Qwen Code session to another account by hand (accounts.md section 5, card S10-o)
//! through the real dispatcher, with a fake `qwen` program: the session stopped by its
//! subscription's 402, a move that carries nothing because every created home shares one runtime
//! directory, the confirmation of the resumed generation, the rollback, the refusal of a plain
//! home, and a session that was touched after its limit.

use std::sync::Mutex;

use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::io::AsyncReadExt;

use super::*;

#[path = "usage_view.rs"]
mod usage_view;

/// The session file of the recorded subscription 402 (`README.md`): it holds the `api_error` of
/// the prompt below.
const RECORD: &str = include_str!("session-quota-subscription.jsonl");
const PROMPT: &str = "00000000-0000-4000-8000-000000000003########0";
const SLUG: &str = "projects/-fixture/chats";

/// What the fake `qwen` was started with.
struct Launch {
    pid: u32,
    home: Option<PathBuf>,
    runtime: Option<PathBuf>,
    args: Vec<String>,
}

type Launches = Arc<Mutex<Vec<Launch>>>;

fn poll<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let bound = Instant::now() + BOUND;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < bound, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A fixture whose core waits for a resumed generation and whose `qwen` records each launch.
fn fixture() -> (Fixture, Launches) {
    let fixture = Fixture::with_config(FakeContainment::Cgroup, None, |config| {
        let dir = config.root.join("ade/config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), "move_confirm_ms = 120000\n").unwrap();
    });
    fs::create_dir_all(&fixture.bin).unwrap();
    // A launch names the program by its path, and the path has to exist.
    fs::write(fixture.bin.join("qwen"), "").unwrap();
    let launches = Launches::default();
    let shared = launches.clone();
    fixture.machine.register_program(
        fixture.bin.join("qwen"),
        Arc::new(move |process, args| {
            if args == ["--version"] {
                process.write_out(b"0.29.9\n").unwrap();
                return;
            }
            let path = |name: &str| {
                process
                    .environment()
                    .get(OsStr::new(name))
                    .map(PathBuf::from)
            };
            shared.lock().unwrap().push(Launch {
                pid: process.pid(),
                home: path("QWEN_HOME"),
                runtime: path("QWEN_RUNTIME_DIR"),
                args,
            });
            process.write_out(b"ADE role fixture\n").unwrap();
            let _ = process.sleep(Duration::from_secs(60));
        }),
    );
    (fixture, launches)
}

impl Fixture {
    /// An account ADE made: its home is below ADE's accounts folder and shares the runtime
    /// directory. Returns the account's id and its canonical home.
    fn qw_created(&mut self, label: &str) -> (Value, PathBuf) {
        let account = ok(self.write(
            "account.create",
            json!({"client":"qwen_code","label":label,"kind":"subscription","overage":"none"}),
        ))["account"]
            .clone();
        let home = PathBuf::from(account["home"]["canonical_path"].as_str().unwrap());
        (account["id"].clone(), home)
    }

    /// An account the owner had: its sessions stay in its own folder.
    fn qw_adopted(&mut self, name: &str) -> (Value, PathBuf) {
        let home = self.account_home.with_file_name(name);
        fs::create_dir_all(&home).unwrap();
        let account = ok(self.write(
            "account.register",
            json!({
                "client":"qwen_code","path":home,"kind":"subscription","label":name,
                "overage":"none",
            }),
        ))["account"]
            .clone();
        let home = PathBuf::from(account["home"]["canonical_path"].as_str().unwrap());
        (account["id"].clone(), home)
    }

    fn qw_runtime(&self) -> PathBuf {
        let paths = &self.core.client.paths;
        let runtime = paths.dirs().data.join("accounts").join("qwen_code-runtime");
        paths.canonicalize(&runtime).unwrap().as_path().to_owned()
    }

    fn qw_report(&mut self, tab: &Value, generation: u64, event: &str, payload: Value) {
        let args = json!({
            "terminal_id":tab,"generation":generation,"source":"qwen_hook","event":event,
            "payload_bytes":payload.to_string().len(),"payload":payload,"truncated":false,
        });
        self.core.write(
            &mut *self.connection,
            &json!({"t":"ntf","op":"adapter.report","args":args}),
        );
    }

    fn qw_tab(&mut self, tab: &Value) -> Value {
        self.listed()
            .into_iter()
            .find(|candidate| candidate["id"] == *tab)
            .expect("the tab is listed")
    }

    fn qw_count(&self, sql: &str, params: impl rusqlite::Params) -> i64 {
        self.db().query_row(sql, params, |row| row.get(0)).unwrap()
    }

    /// The account the role is saved on.
    fn qw_saved(&self, role: &str) -> Value {
        let saved: String = self
            .db()
            .query_row(
                "SELECT account_id FROM role_accounts WHERE role_id = ?1 AND client = 'qwen_code'",
                [role],
                |row| row.get(0),
            )
            .unwrap();
        Value::from(saved)
    }

    fn qw_wait(&mut self, id: &Value, state: &str) -> Value {
        let mut last = Value::Null;
        let bound = Instant::now() + BOUND;
        while Instant::now() < bound {
            last = ok(self.read("account.move.get", json!({"move_id":id})))["move"].clone();
            if last["state"] == state {
                return last;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the move did not reach {state}: {last}");
    }

    fn qw_wait_generation(&mut self, tab: &Value, generation: u64) {
        poll("the next generation", || {
            let listed = self.qw_tab(tab);
            (listed["generation"] == generation && listed["state"] == "running").then_some(())
        });
    }
}

/// A role stopped by its subscription's 402 on one account, with a second account to move to.
struct Setup {
    fixture: Fixture,
    launches: Launches,
    first: Value,
    source: Value,
    target: Value,
    source_home: PathBuf,
    target_home: PathBuf,
    /// The directory that holds the session record while the source runs.
    runtime: PathBuf,
    id: String,
}

/// The source and the target are made by ADE, or adopted from the owner.
fn at_limit(source_adopted: bool, target_adopted: bool) -> Setup {
    at_limit_with_settings(source_adopted, target_adopted, false)
}

fn at_limit_with_settings(source_adopted: bool, target_adopted: bool, auto_move: bool) -> Setup {
    let (mut fixture, launches) = fixture();
    let account = |fixture: &mut Fixture, adopted: bool, name: &str| {
        if adopted {
            fixture.qw_adopted(name)
        } else {
            fixture.qw_created(name)
        }
    };
    let (source, source_home) = account(&mut fixture, source_adopted, "qwen-source");
    let (target, target_home) = account(&mut fixture, target_adopted, "qwen-target");
    let runtime = if source_adopted {
        source_home.clone()
    } else {
        fixture.qw_runtime()
    };
    let mut args = fixture.start_args();
    args["client"] = json!("qwen_code");
    args["account_id"] = source.clone();
    let first = ok(fixture.write("agent.start", args));
    let id = first["terminal"]["agent"]["session"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut setup = Setup {
        fixture,
        launches,
        first,
        source,
        target,
        source_home,
        target_home,
        runtime,
        id,
    };
    if auto_move {
        ok(setup.fixture.read(
            "account.project.set",
            json!({
                "project_id":setup.fixture.project,"auto_move":true,
                "allowed":[{"account_id":setup.target,"spend_cap":null}],
            }),
        ));
    }
    // The session's record is written as the first turn ends: the 402 is in it.
    let record = setup.record();
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, RECORD).unwrap();
    let (tab, generation, id) = (setup.tab(), setup.generation(), setup.id.clone());
    setup.fixture.qw_report(
        &tab,
        generation,
        "SessionStart",
        json!({
            "hook_event_name":"SessionStart","session_id":id,"source":"startup",
            "transcript_path":record,
        }),
    );
    poll("a verified session", || {
        let listed = setup.fixture.qw_tab(&tab);
        (listed["agent"]["session"]["verification"] == "verified").then_some(())
    });
    setup.fixture.qw_report(
        &tab,
        generation,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":id,"prompt_id":PROMPT}),
    );
    setup.fixture.qw_report(
        &tab,
        generation,
        "StopFailure",
        json!({
            "hook_event_name":"StopFailure","session_id":id,"prompt_id":PROMPT,
            "error":"billing_error","error_details":"402 quota exhausted",
        }),
    );
    poll("the usage limit", || {
        let listed = setup.fixture.qw_tab(&tab);
        (listed["agent"]["state"] == "at_limit"
            && listed["agent"]["limit"]["kind"] == "usage_limit")
            .then_some(())
    });
    setup
}

impl Setup {
    fn generation(&self) -> u64 {
        self.first["terminal"]["generation"].as_u64().unwrap()
    }

    fn tab(&self) -> Value {
        self.first["terminal"]["id"].clone()
    }

    /// The session's record in the folder that holds it while the source runs.
    fn record(&self) -> PathBuf {
        self.runtime.join(SLUG).join(format!("{}.jsonl", self.id))
    }

    fn request_move(&mut self) -> Value {
        let args = json!({
            "terminal_id":self.tab(),"expect_generation":self.generation(),
            "to_account_id":self.target,
        });
        self.fixture.write("account.move", args)
    }

    fn start_move(&mut self) -> Value {
        let reply = self.request_move();
        ok(reply)["move"].clone()
    }

    /// The resumed generation's `SessionStart` hook.
    fn resumed(&mut self, generation: u64, transcript: &Path) {
        let (tab, id) = (self.tab(), self.id.clone());
        self.fixture.qw_report(
            &tab,
            generation,
            "SessionStart",
            json!({
                "hook_event_name":"SessionStart","session_id":id,"source":"resume",
                "transcript_path":transcript,
            }),
        );
    }

    /// The refusal of a move request: its `reason`, with the tab still running and no move row.
    fn refused(&mut self) -> Value {
        let reply = self.request_move();
        let reason = failed(reply, "move_not_supported", false)["reason"].clone();
        let tab = self.tab();
        assert_eq!(self.fixture.qw_tab(&tab)["state"], "running");
        assert_eq!(
            self.fixture
                .qw_count("SELECT COUNT(*) FROM account_moves", []),
            0
        );
        assert_eq!(self.launches.lock().unwrap().len(), 1);
        reason
    }
}

#[test]
fn a_verified_qwen_limit_prompt_skips_a_target_without_cli_quota() {
    let mut setup = at_limit_with_settings(false, false, true);
    let skipped = poll("automatic Qwen move blocked", || {
        setup
            .fixture
            .db()
            .query_row("SELECT skipped FROM account_move_blocks", [], |row| {
                row.get::<_, String>(0)
            })
            .ok()
    });
    assert_eq!(
        serde_json::from_str::<Value>(&skipped).unwrap(),
        json!([{"account_id":setup.target,"reason":"reading_unknown"}]),
    );
    assert_eq!(setup.fixture.qw_tab(&setup.tab())["generation"], 1);
    assert_eq!(
        setup
            .fixture
            .qw_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
}

#[test]
fn automatic_qwen_move_skips_api_key_auth() {
    let mut setup = at_limit(false, false);
    fs::write(
        setup.target_home.join("settings.json"),
        r#"{"security":{"auth":{"selectedType":"openai"}}}"#,
    )
    .unwrap();
    ok(setup.fixture.read("account.project.set", json!({
        "project_id":setup.fixture.project,"auto_move":true,"allowed":[{"account_id":setup.target,"spend_cap":null}],
    })));
    let skipped = poll("automatic move blocked", || {
        setup
            .fixture
            .db()
            .query_row("SELECT skipped FROM account_move_blocks", [], |row| {
                row.get::<_, String>(0)
            })
            .ok()
    });
    assert_eq!(
        serde_json::from_str::<Value>(&skipped).unwrap(),
        json!([
            {"account_id":setup.target,"reason":"billing_route_unknown"},
        ])
    );
    assert_eq!(setup.fixture.qw_tab(&setup.tab())["generation"], 1);
    assert_eq!(
        setup
            .fixture
            .qw_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
}

#[test]
fn a_session_stopped_at_its_quota_resumes_with_the_same_id_on_the_target() {
    let mut setup = at_limit(false, false);
    let (tab, generation) = (setup.tab(), setup.generation());
    let record = setup.record();
    let history = fs::read(&record).unwrap();
    let shared = setup.fixture.qw_runtime();
    let started = setup.start_move();
    assert_eq!(started["state"], "waiting_turn_end");
    assert_eq!(started["trigger"], "manual");
    assert_eq!(started["client"], "qwen_code");
    assert_eq!(started["from_account_id"], setup.source);
    assert_eq!(started["to_account_id"], setup.target);
    assert_eq!(started["vendor_session_id"], setup.id);
    assert_eq!(started["evidence"]["signal"], "qwen_quota_exhausted");

    let verifying = setup.fixture.qw_wait(&started["move_id"], "verifying");
    assert_eq!(verifying["outcome"], Value::Null);
    // Nothing was carried: no file, in the record of the move or on disk beside the shared one.
    assert_eq!(verifying["failure"], Value::Null);
    assert_eq!(
        setup.fixture.qw_count(
            "SELECT COUNT(*) FROM account_moves WHERE carried IS NOT NULL",
            []
        ),
        0
    );
    assert!(!setup.target_home.join("projects").exists());
    // The old generation ended without closing the tab, and the next one runs on the target
    // with the same session id and the same runtime directory.
    setup.fixture.qw_wait_generation(&tab, generation + 1);
    poll("the second launch", || {
        (setup.launches.lock().unwrap().len() >= 2).then_some(())
    });
    {
        let launches = setup.launches.lock().unwrap();
        assert_eq!(launches.len(), 2);
        assert_eq!(
            launches[0].home.as_deref(),
            Some(setup.source_home.as_path())
        );
        assert_eq!(
            launches[1].home.as_deref(),
            Some(setup.target_home.as_path())
        );
        for launch in launches.iter() {
            assert_eq!(launch.runtime.as_deref(), Some(shared.as_path()));
        }
        let resume = launches[1]
            .args
            .iter()
            .position(|arg| arg == "--resume")
            .unwrap();
        assert_eq!(launches[1].args[resume + 1], setup.id);
        // Both launches are routed to the subscription sign-in, whatever the homes' settings say.
        for launch in launches.iter() {
            assert!(
                launch
                    .args
                    .windows(2)
                    .any(|pair| pair[0] == "--auth-type" && pair[1] == "qwen-subscription")
            );
        }
    }
    // The binding changes only in the `done` transaction.
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(setup.fixture.qw_saved(&role), setup.source);
    assert_eq!(
        setup
            .fixture
            .qw_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );

    setup.resumed(generation + 1, &record);
    let done = setup.fixture.qw_wait(&started["move_id"], "done");
    assert_eq!(done["outcome"], "moved");
    assert_eq!(done["lost"], json!([]));
    assert_eq!(done["failure"], Value::Null);
    let binding = setup.fixture.qw_tab(&tab)["accounts"][0].clone();
    assert_eq!(binding["account_id"], setup.target);
    assert_eq!(binding["resolved_by"], "explicit");
    assert_eq!(setup.fixture.qw_saved(&role), setup.target);
    // The 402 carries no reset time, so the departure has no end: it holds until the source
    // shows room again (accounts.md 5.2).
    let until: Option<i64> = setup
        .fixture
        .db()
        .query_row(
            "SELECT until FROM account_departures WHERE role_key = ?1 AND account_id = ?2",
            params![role, setup.source.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(until, None);
    // The history the source wrote is the file the target resumed, byte for byte.
    assert_eq!(fs::read(&record).unwrap(), history);
}

/// The launch's own environment passes the check that the form's preview passed.
#[test]
fn a_qwen_move_shown_as_paid_by_the_subscription_goes_on() {
    let mut setup = at_limit(false, false);
    let (tab, generation, record) = (setup.tab(), setup.generation(), setup.record());
    let mut args = json!({
        "terminal_id":tab,"expect_generation":generation,"to_account_id":setup.target,
    });
    let preview = ok(setup.fixture.read("account.move.preview", args.clone()));
    assert_eq!(preview["billing_route_verified"], true);
    args["expect_billing_route_verified"] = json!(true);
    let started = ok(setup.fixture.write("account.move", args))["move"].clone();
    setup.fixture.qw_wait_generation(&tab, generation + 1);
    setup.resumed(generation + 1, &record);
    let done = setup.fixture.qw_wait(&started["move_id"], "done");
    assert_eq!(done["outcome"], "moved", "{done}");
}

#[test]
fn a_session_that_was_not_stopped_by_the_quota_is_refused_and_not_stopped() {
    let (mut fixture, _launches) = fixture();
    let (source, _) = fixture.qw_created("qwen-source");
    let (target, _) = fixture.qw_created("qwen-target");
    let mut args = fixture.start_args();
    args["client"] = json!("qwen_code");
    args["account_id"] = source;
    let first = ok(fixture.write("agent.start", args));
    let (tab, generation) = (
        first["terminal"]["id"].clone(),
        first["terminal"]["generation"].as_u64().unwrap(),
    );
    let id = first["terminal"]["agent"]["session"]["id"].clone();
    let refused = |fixture: &mut Fixture| {
        let reply = fixture.write(
            "account.move",
            json!({"terminal_id":tab,"expect_generation":generation,"to_account_id":target}),
        );
        failed(reply, "move_not_supported", false)["reason"].clone()
    };
    // No verified binding yet.
    assert_eq!(refused(&mut fixture), "no_session_id");
    let record = fixture
        .qw_runtime()
        .join(SLUG)
        .join(format!("{}.jsonl", id.as_str().unwrap()));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, RECORD).unwrap();
    fixture.qw_report(
        &tab,
        generation,
        "SessionStart",
        json!({
            "hook_event_name":"SessionStart","session_id":id,"source":"startup",
            "transcript_path":record,
        }),
    );
    poll("a verified session", || {
        (fixture.qw_tab(&tab)["agent"]["session"]["verification"] == "verified").then_some(())
    });
    // Waiting for input is not a limit.
    assert_eq!(refused(&mut fixture), "not_at_limit");
    fixture.qw_report(
        &tab,
        generation,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":id,"prompt_id":PROMPT}),
    );
    poll("running", || {
        (fixture.qw_tab(&tab)["agent"]["state"] == "running").then_some(())
    });
    assert_eq!(refused(&mut fixture), "not_idle");
    // Another provider's 402 is the role's limit, not the account's quota. The record is
    // written before the failure, so that the failure finds it.
    fs::write(&record, RECORD.replace("qwen-subscription", "openai")).unwrap();
    fixture.qw_report(
        &tab,
        generation,
        "StopFailure",
        json!({
            "hook_event_name":"StopFailure","session_id":id,"prompt_id":PROMPT,
            "error":"billing_error","error_details":"402 quota exhausted",
        }),
    );
    poll("at_limit", || {
        (fixture.qw_tab(&tab)["agent"]["state"] == "at_limit").then_some(())
    });
    assert_eq!(
        fixture.qw_tab(&tab)["agent"]["limit"]["kind"],
        "credits_depleted"
    );
    assert_eq!(refused(&mut fixture), "not_at_limit");
    // Nothing was stopped or recorded.
    assert_eq!(fixture.qw_tab(&tab)["state"], "running");
    assert_eq!(
        fixture.qw_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
}

#[test]
fn text_typed_after_the_limit_makes_the_session_not_idle() {
    let mut setup = at_limit(false, false);
    // The owner types into the stopped session: the move would drop what was typed.
    let mut connection = setup.fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    setup.fixture.core.write(&mut *connection, &greeting);
    assert_eq!(setup.fixture.core.read(&mut *connection)["t"], "welcome");
    let attached = ok(stream_request(
        &setup.fixture.core,
        &mut *connection,
        30,
        "terminal.attach",
        json!({"terminal_id":setup.tab(),"mode":"control"}),
    ));
    ok(stream_request(
        &setup.fixture.core,
        &mut *connection,
        31,
        "terminal.input",
        json!({
            "stream":attached["stream"],"expect_generation":setup.generation(),
            "data":STANDARD.encode("hello"),
        }),
    ));
    assert_eq!(setup.refused(), "not_idle");
}

/// A request on a connection with an attached tab: the events before its response and the tab's
/// output chunks (binary frames) are skipped.
fn stream_request(
    core: &Core,
    stream: &mut dyn IpcStream,
    id: u32,
    op: &str,
    args: Value,
) -> Value {
    core.write(
        stream,
        &json!({"t": "req", "id": id, "op": op, "args": args}),
    );
    loop {
        let frame: Value = core.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let size = stream.read_u32().await.unwrap() as usize;
                    let kind = stream.read_u8().await.unwrap();
                    let mut body = vec![0; size - 1];
                    stream.read_exact(&mut body).await.unwrap();
                    if kind == 0 {
                        return serde_json::from_slice(&body).unwrap();
                    }
                }
            })
            .await
            .expect("bounded local I/O")
        });
        if frame["t"] == "res" && frame["id"] == id {
            return frame;
        }
    }
}

#[test]
fn a_home_adopted_from_the_owner_is_refused_with_plain_home_as_source_or_target() {
    // The target keeps its sessions in its own folder: the shared runtime directory misses them.
    let mut setup = at_limit(false, true);
    assert_eq!(setup.refused(), "plain_home");
    // The source does: the target would not find the record.
    let mut setup = at_limit(true, false);
    assert_eq!(setup.refused(), "plain_home");
    // Both adopted.
    let mut setup = at_limit(true, true);
    assert_eq!(setup.refused(), "plain_home");
}

#[test]
fn a_transcript_outside_the_shared_directory_rolls_the_move_back_to_the_source() {
    let mut setup = at_limit(false, false);
    let (tab, generation) = (setup.tab(), setup.generation());
    let record = setup.record();
    let started = setup.start_move();
    setup.fixture.qw_wait(&started["move_id"], "verifying");
    // The client reports a record in the target's own folder, not the shared one.
    let elsewhere = setup
        .target_home
        .join(SLUG)
        .join(format!("{}.jsonl", setup.id));
    fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    fs::write(&elsewhere, RECORD).unwrap();
    setup.resumed(generation + 1, &elsewhere);
    // The rollback starts the source account's generation again, with the same session.
    setup.fixture.qw_wait_generation(&tab, generation + 2);
    poll("the third launch", || {
        (setup.launches.lock().unwrap().len() >= 3).then_some(())
    });
    {
        let launches = setup.launches.lock().unwrap();
        assert_eq!(launches.len(), 3);
        assert_eq!(
            launches[2].home.as_deref(),
            Some(setup.source_home.as_path())
        );
        let resume = launches[2]
            .args
            .iter()
            .position(|arg| arg == "--resume")
            .unwrap();
        assert_eq!(launches[2].args[resume + 1], setup.id);
    }
    setup.resumed(generation + 2, &record);
    let done = setup.fixture.qw_wait(&started["move_id"], "failed");
    assert_eq!(done["outcome"], "rolled_back");
    assert_eq!(done["lost"], json!([]));
    assert_eq!(done["failure"]["code"], "not_resumable");
    // The tab shows the source again, and nothing else changed.
    let listed = setup.fixture.qw_tab(&tab);
    assert_eq!(listed["state"], "running");
    assert_eq!(listed["accounts"][0]["account_id"], setup.source);
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(setup.fixture.qw_saved(&role), setup.source);
    assert_eq!(
        setup
            .fixture
            .qw_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );
    assert_eq!(
        setup.fixture.qw_count(
            "SELECT COUNT(*) FROM account_moves WHERE finished_at IS NULL",
            []
        ),
        0
    );
}

#[test]
fn a_target_that_fails_the_admission_rule_is_refused_with_its_reason() {
    let mut setup = at_limit(false, false);
    let refuse = |setup: &mut Setup| {
        let reply = setup.request_move();
        assert_eq!(reply["ok"], false, "{reply}");
        reply
    };
    // The role left the target on its own quota stop, which had no end: the target is not taken
    // back, and no reading is needed to say so, nor does a sign-in change end it.
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    setup
        .fixture
        .db()
        .execute(
            "INSERT INTO account_departures (role_key, account_id, until) VALUES (?1, ?2, NULL)",
            params![role, setup.target.as_str().unwrap()],
        )
        .unwrap();
    let reply = refuse(&mut setup);
    assert_eq!(
        failed(reply, "no_move_target", false)["skipped"],
        json!({"account_id":setup.target,"reason":"left_on_limit"})
    );
    setup
        .fixture
        .db()
        .execute(
            "DELETE FROM account_departures WHERE account_id = ?1",
            [setup.target.as_str().unwrap()],
        )
        .unwrap();
    // The target's last turn ended at its own quota: its reading says so, whatever its age.
    let reading = json!({
        "source":"qwen_quota_error","read_at":"2020-01-01T00:00:00.000Z","verdict":"full",
        "windows":[{
            "name":"quota","used_percent":null,"resets_at":null,"window_minutes":null,
            "reached":true,
        }],
    });
    setup
        .fixture
        .db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)",
            params![setup.target.as_str().unwrap(), reading.to_string()],
        )
        .unwrap();
    let reply = refuse(&mut setup);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    assert_eq!(
        skipped,
        json!({"account_id":setup.target,"reason":"reading_full"})
    );
    setup
        .fixture
        .db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [setup.target.as_str().unwrap()],
        )
        .unwrap();
    // The owner has not said the plan has no overage: metered, and no Qwen program is asked.
    let target = setup.target.clone();
    ok(setup.fixture.read(
        "account.update",
        json!({"account_id":target,"overage":"unknown"}),
    ));
    let reply = refuse(&mut setup);
    let details = failed(reply, "metered_target", false);
    assert_eq!(details["account_id"], setup.target);
    assert_eq!(details["missing"], json!(["enforced_cap", "confirm_spend"]));
    // A target of another client, and the source itself.
    let claude = setup.fixture.account();
    let reply = setup.fixture.write(
        "account.move",
        json!({
            "terminal_id":setup.tab(),"expect_generation":setup.generation(),
            "to_account_id":claude,
        }),
    );
    assert_eq!(reply["error"]["code"], "invalid_argument");
    assert_eq!(reply["error"]["details"]["reason"], "client_mismatch");
    let reply = setup.fixture.write(
        "account.move",
        json!({
            "terminal_id":setup.tab(),"expect_generation":setup.generation(),
            "to_account_id":setup.source,
        }),
    );
    assert_eq!(reply["error"]["details"]["reason"], "same_account");
    // Nothing was stopped or started.
    assert_eq!(setup.launches.lock().unwrap().len(), 1);
    assert_eq!(
        setup
            .fixture
            .qw_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
}

#[test]
fn a_quota_reading_whose_reset_has_passed_is_room_for_a_move() {
    let mut setup = at_limit(false, false);
    let reading = |resets: &str| {
        json!({
            "source":"qwen_quota_error","read_at":"2020-01-01T00:00:00.000Z","verdict":"full",
            "windows":[{
                "name":"quota","used_percent":null,"resets_at":resets,"window_minutes":null,
                "reached":true,
            }],
        })
    };
    let put = |setup: &Setup, reading: Value| {
        setup
            .fixture
            .db()
            .execute(
                "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)",
                params![setup.target.as_str().unwrap(), reading.to_string()],
            )
            .unwrap();
    };
    // A reset still ahead is full.
    put(&setup, reading("2099-01-01T00:00:00.000Z"));
    let reply = setup.request_move();
    assert_eq!(
        failed(reply, "no_move_target", false)["skipped"]["reason"],
        "reading_full"
    );
    // A reset that passed is room.
    put(&setup, reading("2020-01-02T00:00:00.000Z"));
    let started = setup.start_move();
    assert_eq!(started["state"], "waiting_turn_end");
}

#[test]
fn relaunch_resumes_qwen_in_the_shared_runtime_after_the_targets_quota_resets() {
    let mut setup = at_limit(false, false);
    let (tab, generation) = (setup.tab(), setup.generation());
    let role = setup.first["role"]["id"].clone();
    let core = &setup.fixture.core;
    let mut connection = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    core.write(&mut *connection, &greeting);
    assert_eq!(
        core.read(&mut *connection)["features"],
        greeting["features"]
    );
    let preview_args =
        json!({"role_id":role,"target":{"session":"resume","account_id":setup.target}});
    let preview = ok(core.request(
        &mut *connection,
        13,
        "agent.handover_pack",
        preview_args.clone(),
    ));
    assert_eq!(preview["resume"]["available"], true);
    assert_eq!(preview["resume"]["via"], "move");
    assert_eq!(
        setup
            .fixture
            .db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at)
             SELECT ?1, json_set(reading, '$.read_at', '2020-01-01T00:00:00Z',
               '$.windows[0].resets_at', '2020-01-02T00:00:00Z'), 1577836800000
             FROM account_readings WHERE account_id = ?2",
                rusqlite::params![setup.target.as_str(), setup.source.as_str()],
            )
            .unwrap(),
        1
    );
    let preview = ok(core.request(&mut *connection, 14, "agent.handover_pack", preview_args));
    assert_eq!(preview["resume"]["available"], true);
    assert_eq!(preview["resume"]["via"], "move");
    assert!(
        !preview["resume"]["deferred"]
            .as_array()
            .unwrap()
            .contains(&json!("reading_now"))
    );

    core.write(&mut *connection, &json!({
        "t":"req","id":15,"op":"agent.relaunch","op_id":uuid::Uuid::now_v7(),"args":{
            "role_id":role,"expect_generation":generation,"session":"resume","account_id":setup.target
        }
    }));
    setup.fixture.qw_wait_generation(&tab, generation + 1);
    setup.resumed(generation + 1, &setup.record());
    let result = ok(setup.fixture.core.read(&mut *connection));
    assert_eq!(result["terminal"]["id"], tab);
    assert_eq!(result["role"]["session"]["id"], setup.id);
    assert_eq!(result["move"]["trigger"], "relaunch");
    assert_eq!(result["move"]["state"], "done");
    assert_eq!(result["move"]["evidence"]["signal"], "qwen_quota_exhausted");
    assert_eq!(setup.fixture.qw_saved(role.as_str().unwrap()), setup.target);
    assert_eq!(
        setup.fixture.qw_count(
            "SELECT COUNT(*) FROM account_moves WHERE carried IS NOT NULL",
            []
        ),
        0
    );
}

#[test]
fn relaunch_refuses_a_plain_qwen_home_before_admission() {
    let mut setup = at_limit(false, true);
    let args = json!({
        "role_id":setup.first["role"]["id"],"expect_generation":setup.generation(),
        "session":"resume","account_id":setup.target,
    });
    let reply = setup.fixture.write("agent.relaunch", args);
    assert_eq!(
        failed(reply, "move_not_supported", false)["reason"],
        "plain_home"
    );
    assert_eq!(
        setup
            .fixture
            .qw_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
    let tab = setup.tab();
    assert_eq!(setup.fixture.qw_tab(&tab)["state"], "running");
}

/// The clients started so far, once there are `count` of them.
fn clients_started(launches: &Launches, count: usize) -> Vec<u32> {
    poll("the started clients", || {
        let pids: Vec<u32> = launches.lock().unwrap().iter().map(|one| one.pid).collect();
        (pids.len() == count).then_some(pids)
    })
}

impl Fixture {
    /// A plain terminal whose program goes on with a saved session, as a past session opens it.
    fn qw_opened(&mut self, session: &str) -> Value {
        let args = json!({
            "cwd":{"kind":"project","project_id":self.project},
            "shell":{"program":self.bin.join("qwen"),"args":["--resume",session]},
        });
        ok(self.write("terminal.create", args))["terminal"].clone()
    }

    /// The refusal names the terminal that has the conversation open, and it still runs.
    fn qw_assert_open_in(&mut self, reply: Value, plain: &Value) {
        assert_eq!(
            failed(reply, "not_resumable", false),
            json!({"reason":"lease_held","terminal":{
                "id":plain["id"],"client":"qwen_code","position":plain["position"],
            }})
        );
        assert_eq!(self.qw_tab(&plain["id"])["state"], "running");
    }
}

/// No way through adehq leads here any more, so the terminal's arguments are set by hand: it has
/// the conversation of an agent that runs.
#[test]
fn a_session_open_in_a_plain_terminal_is_not_moved_and_its_agent_is_not_stopped() {
    let mut setup = at_limit(false, false);
    let (tab, generation) = (setup.tab(), setup.generation());
    let plain = setup.fixture.qw_opened("another-session");
    let changed = setup.fixture.db().execute(
        "UPDATE terminals SET shell_args = json_array('--resume', ?1) WHERE id = ?2",
        rusqlite::params![setup.id, plain["id"].as_str().unwrap()],
    );
    assert_eq!(changed.unwrap(), 1);
    let clients = clients_started(&setup.launches, 2);

    let reply = setup.request_move();
    setup.fixture.qw_assert_open_in(reply, &plain);
    // The agent's client and the terminal's both run on, and there is no third.
    assert_eq!(clients_started(&setup.launches, 2), clients);
    for pid in clients {
        assert!(setup.fixture.machine.identity_of(pid).is_some());
    }
    let running = setup.fixture.qw_tab(&tab);
    assert_eq!(running["state"], "running");
    assert_eq!(running["generation"], generation);
    let moves = "SELECT COUNT(*) FROM account_moves";
    assert_eq!(setup.fixture.qw_count(moves, []), 0);

    let close = json!({"terminal_id":plain["id"]});
    ok(setup.fixture.write("terminal.close", close));
    let started = setup.start_move();
    setup.fixture.qw_wait_generation(&tab, generation + 1);
    let record = setup.record();
    setup.resumed(generation + 1, &record);
    setup.fixture.qw_wait(&started["move_id"], "done");
}

#[test]
fn a_qwen_agent_waits_for_the_terminal_that_has_its_conversation() {
    let (mut fixture, launches) = fixture();
    let (account, _) = fixture.qw_created("qwen-one");
    let mut args = fixture.start_args();
    args["client"] = json!("qwen_code");
    args["account_id"] = account;
    let first = ok(fixture.write("agent.start", args));
    let tab = first["terminal"]["id"].clone();
    let id = first["terminal"]["agent"]["session"]["id"].clone();
    let session = id.as_str().unwrap();
    let record = fixture.qw_runtime().join(SLUG);
    fs::create_dir_all(&record).unwrap();
    let record = record.join(format!("{session}.jsonl"));
    fs::write(&record, RECORD).unwrap();
    fixture.qw_report(
        &tab,
        1,
        "SessionStart",
        json!({
            "hook_event_name":"SessionStart","session_id":id,"source":"startup",
            "transcript_path":record,
        }),
    );
    poll("a verified session", || {
        let session = &fixture.qw_tab(&tab)["agent"]["session"];
        (session["verification"] == "verified" && session["resumable"] == true).then_some(())
    });
    ok(fixture.write("agent.stop", target(&first)));
    let plain = fixture.qw_opened(session);
    let clients = clients_started(&launches, 2);

    let refused = fixture.relaunch(&first, "resume", json!({}));
    fixture.qw_assert_open_in(refused, &plain);
    assert_eq!(clients_started(&launches, 2), clients);
    assert!(fixture.machine.identity_of(clients[1]).is_some());
    assert_eq!(fixture.qw_tab(&tab)["generation"], 1);
    let core = &fixture.core;
    let mut connection = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    core.write(&mut *connection, &greeting);
    core.read(&mut *connection);
    let preview = json!({"role_id":first["role"]["id"],"target":{"session":"resume"}});
    let preview = ok(core.request(&mut *connection, 13, "agent.handover_pack", preview));
    assert_eq!(preview["resume"]["reasons"], json!(["lease_held"]));

    let close = json!({"terminal_id":plain["id"]});
    ok(fixture.write("terminal.close", close));
    let resumed = ok(fixture.relaunch(&first, "resume", json!({})));
    assert_eq!(resumed["terminal"]["generation"], 2);
    clients_started(&launches, 3);
    // The terminal's client and the agent's next one both go on with the agent's first conversation.
    for launch in &launches.lock().unwrap()[1..] {
        let resumed = launch.args.windows(2).find(|pair| pair[0] == "--resume");
        assert_eq!(resumed.unwrap()[1], session);
    }
}

/// recovery.md, one recovery authority (ADE-274): taking a Qwen session back
/// from an outside launcher looks for its record where the resume would, in
/// the runtime folder every created home shares, not in the account's home.
#[test]
fn a_qwen_session_in_the_shared_runtime_is_taken_back_from_outside() {
    let mut setup = at_limit(false, false);
    let (tab, generation) = (setup.tab(), setup.generation());
    let record = setup.record();
    assert!(record.starts_with(setup.fixture.qw_runtime()));
    assert!(!record.starts_with(&setup.source_home));
    poll("a resumable session", || {
        let listed = setup.fixture.qw_tab(&tab);
        (listed["agent"]["session"]["resumable"] == true).then_some(())
    });
    let role = setup.first["role"]["id"].clone();
    ok(setup.fixture.write(
        "agent.stop",
        json!({"role_id":role,"expect_generation":generation}),
    ));
    let policy = |authority: &str, revision: u64, drained: bool| {
        json!({"role_id":role,"on_reboot":true,"on_reset":true,"on_crash":true,
               "authority":authority,"expect_revision":revision,"outside_drained":drained})
    };
    let outside = ok(setup
        .fixture
        .read("role.recovery.set", policy("outside", 0, false)));
    assert_eq!(outside["role"]["recovery"]["authority"], "outside");
    let back = ok(setup
        .fixture
        .read("role.recovery.set", policy("ade", 1, true)));
    assert_eq!(back["role"]["recovery"]["authority"], "ade");
    assert_eq!(back["role"]["recovery"]["revision"], 2);
}

#[test]
fn probe_654_a_resume_of_qwen() {
    for (what, version, settings) in [
        ("as it was", "0.29.9", None),
        ("old", "0.29.8", None),
        ("hooks off", "0.29.9", Some(r#"{"disableAllHooks": true}"#)),
    ] {
        let (mut fixture, _launches) = fixture();
        let (source, home) = fixture.qw_created("qwen-source");
        let mut args = fixture.start_args();
        args["client"] = json!("qwen_code");
        args["account_id"] = source;
        let first = ok(fixture.write("agent.start", args));
        let id = first["terminal"]["agent"]["session"]["id"].clone();
        let tab = first["terminal"]["id"].clone();
        let record = fixture
            .qw_runtime()
            .join(SLUG)
            .join(format!("{}.jsonl", id.as_str().unwrap()));
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(&record, RECORD).unwrap();
        fixture.qw_report(
            &tab,
            1,
            "SessionStart",
            json!({
                "hook_event_name":"SessionStart","session_id":id,"source":"startup",
                "transcript_path":record,
            }),
        );
        poll("a verified session", || {
            let listed = fixture.qw_tab(&tab);
            (listed["agent"]["session"]["verification"] == "verified").then_some(())
        });
        fixture.machine.register_program(
            fixture.bin.join("qwen"),
            Arc::new(move |process, args| {
                if args == ["--version"] {
                    process
                        .write_out(format!("{version}\n").as_bytes())
                        .unwrap();
                    return;
                }
                process.write_out(b"ADE role fixture\n").unwrap();
                let _ = process.sleep(Duration::from_secs(60));
            }),
        );
        if let Some(settings) = settings {
            fs::write(home.join("settings.json"), settings).unwrap();
        }
        let answer = fixture.relaunch(&first, "resume", json!({}));
        println!(
            "PROBE qwen {what}: ok {} error {}",
            answer["ok"], answer["error"]
        );
        println!("PROBE qwen {what}: tab {}", fixture.qw_tab(&tab)["state"]);
    }
}
