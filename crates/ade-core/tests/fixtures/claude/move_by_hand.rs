//! Moving a Claude session to another account by hand (accounts.md section 5)
//! through the real dispatcher, with fake programs for the vendor client: the
//! admission rule, the carry of the transcript, the confirmation of the
//! resumed generation, the rollback, a close that wins, and a crash in each
//! state.

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering as Atomic},
        mpsc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use ade_platform::fake::ProcCtx;
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::io::AsyncReadExt;

use super::*;
use crate::claude_answers;

#[path = "ownership_replay.rs"]
mod ownership_replay;

/// What the fake `claude` says about its limits for one config directory.
#[derive(Clone, Copy)]
enum Usage {
    Room,
    Full,
    Unreadable,
    /// The service gives no numbers for some minutes.
    Refused,
    /// The service gives none, and the client has its own copy of 80 seconds ago.
    Copy,
    /// The client answers from its copy of 30 seconds ago and renews the sign-in for a second more.
    Renewing,
}

struct Launch {
    config: Option<PathBuf>,
    args: Vec<String>,
}

/// The client command a hold stops.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    /// The question about the limits in a move's check.
    Usage,
    /// The version probe of a launch's planning.
    Version,
}

/// Holds one command of one home from the moment it is set until it is
/// released: a move waits there, so the test can act while it waits.
struct Hold {
    home: PathBuf,
    on: Held,
    reached: AtomicBool,
    released: AtomicBool,
}

impl Hold {
    fn reached(&self) -> bool {
        self.reached.load(Atomic::SeqCst)
    }

    fn release(&self) {
        self.released.store(true, Atomic::SeqCst);
    }
}

/// The fake client: it records each launch and answers the status and usage
/// commands per config directory.
#[derive(Default)]
struct Claude {
    launches: Mutex<Vec<Launch>>,
    usage: Mutex<HashMap<PathBuf, Usage>>,
    method: Mutex<HashMap<PathBuf, &'static str>>,
    probes: Mutex<HashMap<PathBuf, usize>>,
    statuses: Mutex<HashMap<PathBuf, usize>>,
    hold: Mutex<Option<Arc<Hold>>>,
    renewing: AtomicBool,
    /// `claude auth status` ran beside a renewal.
    beside: AtomicBool,
}

impl Claude {
    /// Hold every `on` command of `home` from now on.
    fn hold(&self, home: &Path, on: Held) -> Arc<Hold> {
        let hold = Arc::new(Hold {
            home: home.to_owned(),
            on,
            reached: AtomicBool::new(false),
            released: AtomicBool::new(false),
        });
        *self.hold.lock().unwrap() = Some(hold.clone());
        hold
    }

    /// Waits while a hold on `on` of `home` is set; false once the process is gone.
    fn held(&self, home: &Path, on: Held, process: &ProcCtx) -> bool {
        let hold = self.hold.lock().unwrap().clone();
        if let Some(hold) = hold.filter(|hold| hold.home == home && hold.on == on) {
            hold.reached.store(true, Atomic::SeqCst);
            while !hold.released.load(Atomic::SeqCst) {
                if process.sleep(Duration::from_millis(10)).is_err() {
                    return false;
                }
            }
        }
        true
    }

    fn launches(&self) -> usize {
        self.launches.lock().unwrap().len()
    }

    fn probes(&self, home: &Path) -> usize {
        self.probes.lock().unwrap().get(home).copied().unwrap_or(0)
    }

    /// How often `claude auth status` ran for `home`.
    fn statuses(&self, home: &Path) -> usize {
        let statuses = self.statuses.lock().unwrap();
        statuses.get(home).copied().unwrap_or(0)
    }

    fn says(&self, home: &Path, usage: Usage) {
        self.usage.lock().unwrap().insert(home.to_owned(), usage);
    }
}

fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn rfc3339(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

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

/// A fixture whose core reads limits at once and waits `confirm_ms` for a
/// resumed generation. Linux only, like the usage reader the target's
/// reading comes from.
fn moving(confirm_ms: u64) -> Option<(Fixture, Arc<Claude>)> {
    moving_with_resolve_hook(confirm_ms, None)
}

fn moving_with_resolve_hook(
    confirm_ms: u64,
    before_resolve: Option<Arc<ResolveHook>>,
) -> Option<(Fixture, Arc<Claude>)> {
    moving_with(format!("move_confirm_ms = {confirm_ms}\n"), before_resolve)
}

fn moving_with(
    lines: String,
    before_resolve: Option<Arc<ResolveHook>>,
) -> Option<(Fixture, Arc<Claude>)> {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "the Claude move fixture is Linux-only, and Windows does not have the Claude probe (ADE-473)",
        );
        return None;
    }
    let fixture = Fixture::with_resolve_hook(
        FakeContainment::Cgroup,
        None,
        move |config| {
            let dir = config.root.join("ade/config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("config.toml"),
                format!("reading_min_interval_ms = 1\n{lines}"),
            )
            .unwrap();
        },
        before_resolve,
    );
    let claude = Arc::new(Claude::default());
    let shared = claude.clone();
    let default_home = fixture.account_home.clone();
    fixture.machine.register_program(
        fixture.bin.join("claude"),
        Arc::new(move |process: ProcCtx, args: Vec<String>| {
            let config = process
                .environment()
                .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                .map(PathBuf::from);
            let home = config.clone().unwrap_or_else(|| default_home.clone());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match args.as_slice() {
                ["--version"] => {
                    if !shared.held(&home, Held::Version, &process) {
                        return;
                    }
                    process.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                }
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let mut statuses = shared.statuses.lock().unwrap();
                    *statuses.entry(home.clone()).or_default() += 1;
                    drop(statuses);
                    if shared.renewing.load(Atomic::SeqCst) {
                        shared.beside.store(true, Atomic::SeqCst);
                    }
                    let method = shared
                        .method
                        .lock()
                        .unwrap()
                        .get(&home)
                        .copied()
                        .unwrap_or("claude.ai");
                    let mut status = json!({
                        "configDirectory": home, "authMethod": method, "subscriptionType": "pro",
                    });
                    ownership_replay::add_status_owner(&home, &mut status);
                    process.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["mcp", "serve"] => claude_answers::answer(&process),
                question if claude_answers::asked(question) => {
                    *shared
                        .probes
                        .lock()
                        .unwrap()
                        .entry(home.clone())
                        .or_default() += 1;
                    if !shared.held(&home, Held::Usage, &process) {
                        return;
                    }
                    let usage = shared
                        .usage
                        .lock()
                        .unwrap()
                        .get(&home)
                        .copied()
                        .unwrap_or(Usage::Room);
                    let used = match usage {
                        Usage::Room | Usage::Copy | Usage::Renewing => 25,
                        Usage::Full => 100,
                        Usage::Unreadable => {
                            process.write_out(b"not json\n").unwrap();
                            return;
                        }
                        Usage::Refused => {
                            claude_answers::without_numbers(&process);
                            return;
                        }
                    };
                    let age = match usage {
                        Usage::Copy => 80,
                        Usage::Renewing => 30,
                        _ => 0,
                    };
                    // Whole seconds would make the second answer within one no newer than the first.
                    let given = chrono::Utc::now().timestamp_millis() - age * 1_000;
                    let reset = given + 3_600_000;
                    let limits = claude_answers::Limits {
                        given,
                        five_hour: (used, reset),
                        seven_day: Some((used, reset + 24 * 3_600_000)),
                    };
                    let renews = matches!(usage, Usage::Renewing);
                    shared.renewing.store(renews, Atomic::SeqCst);
                    claude_answers::answer_with(&process, limits);
                    if renews {
                        let _ = process.sleep(Duration::from_secs(1));
                        shared.renewing.store(false, Atomic::SeqCst);
                    }
                }
                _ => {
                    shared.launches.lock().unwrap().push(Launch {
                        config,
                        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                    });
                    if ownership_replay::serve(&process, &home, &args) {
                        return;
                    }
                    process.write_out(b"ADE role fixture\n").unwrap();
                    let _ = process.sleep(Duration::from_secs(60));
                }
            }
        }),
    );
    Some((fixture, claude))
}

impl Fixture {
    /// Register a second account with its own home.
    fn mv_account(&mut self, name: &str, overage: &str) -> (Value, PathBuf) {
        let home = self.account_home.with_file_name(name);
        fs::create_dir_all(&home).unwrap();
        let home = home.canonicalize().unwrap();
        let account = ok(self.write(
            "account.register",
            json!({
                "client":"claude_code","path":home,"kind":"subscription","label":name,
                "overage":overage,
            }),
        ))["account"]["id"]
            .clone();
        (account, home)
    }

    fn mv_report(&mut self, tab: &Value, generation: u64, event: Option<&str>, payload: Value) {
        let source = if event.is_some() {
            "claude_hook"
        } else {
            "claude_statusline"
        };
        let args = json!({
            "terminal_id":tab,"generation":generation,"source":source,
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,
            "truncated":false,
        });
        self.core.write(
            &mut *self.connection,
            &json!({"t":"ntf","op":"adapter.report","args":args}),
        );
    }

    fn mv_tab(&mut self, tab: &Value) -> Value {
        self.listed()
            .into_iter()
            .find(|candidate| candidate["id"] == *tab)
            .expect("the tab is listed")
    }

    fn mv_session(first: &Value) -> Value {
        first["terminal"]["agent"]["session"]["id"].clone()
    }

    /// Bring the role to the usage limit prompt: a rate-limit failure, a
    /// status line with a full window, then the idle prompt (accounts.md 5.2).
    /// Returns the reset time in seconds.
    fn mv_at_limit(&mut self, first: &Value) -> i64 {
        let tab = first["terminal"]["id"].clone();
        let generation = first["terminal"]["generation"].as_u64().unwrap();
        let id = Self::mv_session(first);
        self.mv_report(
            &tab,
            generation,
            Some("StopFailure"),
            json!({"hook_event_name":"StopFailure","error":"rate_limit","session_id":id}),
        );
        poll("at_limit", || {
            (self.mv_tab(&tab)["agent"]["state"] == "at_limit").then_some(())
        });
        let reset = unix_seconds() + 3_600;
        let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
        let mut line = recorded["statusline"].clone();
        line["session_id"] = id.clone();
        line["prompt_id"] = json!("limit");
        line["rate_limits"] = json!({"five_hour":{"used_percentage":100,"resets_at":reset}});
        self.mv_report(&tab, generation, None, line);
        poll("the usage limit", || {
            (self.mv_tab(&tab)["agent"]["limit"]["kind"] == "usage_limit").then_some(())
        });
        self.mv_idle(first);
        reset
    }

    fn mv_idle(&mut self, first: &Value) {
        let tab = first["terminal"]["id"].clone();
        let generation = first["terminal"]["generation"].as_u64().unwrap();
        let id = Self::mv_session(first);
        self.mv_report(
            &tab,
            generation,
            Some("Notification"),
            json!({"hook_event_name":"Notification","notification_type":"idle_prompt","session_id":id}),
        );
        poll("confirmed idle", || {
            (!self.mv_tab(&tab)["agent"]["idle_confirmed_at"].is_null()).then_some(())
        });
    }

    fn mv_move(&mut self, first: &Value, generation: u64, to: &Value) -> Value {
        self.write(
            "account.move",
            json!({
                "terminal_id":first["terminal"]["id"],"expect_generation":generation,
                "to_account_id":to,
            }),
        )
    }

    fn mv_get(&mut self, id: &Value) -> Value {
        ok(self.read("account.move.get", json!({"move_id":id})))["move"].clone()
    }

    fn mv_wait(&mut self, id: &Value, state: &str) -> Value {
        let mut last = Value::Null;
        let bound = Instant::now() + BOUND;
        while Instant::now() < bound {
            last = self.mv_get(id);
            if last["state"] == state {
                return last;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the move did not reach {state}: {last}");
    }

    /// The resumed generation's `SessionStart` hook.
    fn mv_resumed(&mut self, tab: &Value, generation: u64, id: &Value, transcript: &Path) {
        self.mv_report(
            tab,
            generation,
            Some("SessionStart"),
            json!({"hook_event_name":"SessionStart","session_id":id,"source":"resume","transcript_path":transcript}),
        );
    }

    fn mv_wait_generation(&mut self, tab: &Value, generation: u64) {
        poll("the next generation", || {
            let listed = self.mv_tab(tab);
            (listed["generation"] == generation && listed["state"] == "running").then_some(())
        });
    }

    fn mv_row(&self, sql: &str, params: impl rusqlite::Params) -> Option<Value> {
        self.db()
            .query_row(sql, params, |row| row.get::<_, Option<String>>(0))
            .ok()
            .flatten()
            .map(Value::from)
    }

    fn mv_count(&self, sql: &str, params: impl rusqlite::Params) -> i64 {
        self.db().query_row(sql, params, |row| row.get(0)).unwrap()
    }

    /// A move row a crash could have left, in `state`, for `role_key`.
    fn mv_insert(
        db: &Connection,
        tab: &str,
        role_key: &str,
        from: &Value,
        to: &Value,
        state: &str,
    ) {
        db.execute(
            "INSERT INTO account_moves (move_id, op_id, terminal_id, role_key, generation, client,
               from_account_id, to_account_id, trigger, evidence, vendor_session_id, state, outcome,
               lost, carried, failure, created_at, updated_at, finished_at)
             VALUES (?1, NULL, ?2, ?3, 1, 'claude_code', ?4, ?5, 'manual', NULL, ?6, ?7, NULL, '[]',
               NULL, NULL, 1, 1, NULL)",
            params![
                Uuid::now_v7().to_string(),
                tab,
                role_key,
                from.as_str().unwrap(),
                to.as_str().unwrap(),
                Uuid::now_v7().to_string(),
                state
            ],
        )
        .unwrap();
    }

    /// Stop the core and start another one on the same files, as a crash and
    /// a restart do.
    fn mv_restart(&mut self) {
        self.core.stop(&mut *self.connection);
        let platform = self.machine.another_instance();
        (self.core, self.connection) = connect(platform, &self.machine, &self.bin);
    }
}

/// A request on `stream`, answered after the events that precede its response.
pub(super) fn mv_request(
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
        let frame = mv_frame(core, stream);
        if frame["t"] == "res" && frame["id"] == id {
            return frame;
        }
    }
}

/// The next JSON frame of a stream; the tab's output chunks (binary) are skipped.
pub(super) fn mv_frame(core: &Core, stream: &mut dyn IpcStream) -> Value {
    core.runtime.block_on(async {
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
    })
}

/// A control attachment of its own to a tab, which types into it.
pub(super) struct Typist {
    connection: Box<dyn IpcStream>,
    stream: Value,
}

impl Typist {
    pub(super) fn attach(fixture: &Fixture, tab: &Value) -> Self {
        let mut connection = fixture.core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "accounts"]);
        fixture.core.write(&mut *connection, &greeting);
        assert_eq!(fixture.core.read(&mut *connection)["t"], "welcome");
        let attached = ok(mv_request(
            &fixture.core,
            &mut *connection,
            30,
            "terminal.attach",
            json!({"terminal_id":tab,"mode":"control"}),
        ));
        Self {
            connection,
            stream: attached["stream"].clone(),
        }
    }

    /// Type `text` into generation `generation`, and return the reply.
    pub(super) fn type_text(&mut self, fixture: &Fixture, generation: u64, text: &str) -> Value {
        mv_request(
            &fixture.core,
            &mut *self.connection,
            31,
            "terminal.input",
            json!({"stream":self.stream,"expect_generation":generation,"data":STANDARD.encode(text)}),
        )
    }
}

/// A role at the usage limit prompt on the default account, a second account
/// with room and no overage, and the transcript the move will carry.
struct Setup {
    fixture: Fixture,
    claude: Arc<Claude>,
    first: Value,
    source: Value,
    target: Value,
    target_home: PathBuf,
    reset: i64,
}

fn at_limit() -> Option<Setup> {
    at_limit_with_resolve_hook(None)
}

fn at_limit_with_resolve_hook(before_resolve: Option<Arc<ResolveHook>>) -> Option<Setup> {
    at_limit_in(moving_with_resolve_hook(120_000, before_resolve))
}

fn at_limit_in(moving: Option<(Fixture, Arc<Claude>)>) -> Option<Setup> {
    let (mut fixture, claude) = moving?;
    let source = fixture.account();
    let (target, target_home) = fixture.mv_account("claude-second", "none");
    let first = fixture.start();
    fixture.verify(&first, "startup");
    fs::write(fixture.transcript(&first), "one\ntwo\n").unwrap();
    let reset = fixture.mv_at_limit(&first);
    Some(Setup {
        fixture,
        claude,
        first,
        source,
        target,
        target_home,
        reset,
    })
}

impl Setup {
    fn generation(&self) -> u64 {
        self.first["terminal"]["generation"].as_u64().unwrap()
    }

    fn tab(&self) -> Value {
        self.first["terminal"]["id"].clone()
    }

    fn start_move(&mut self) -> Value {
        let generation = self.generation();
        let target = self.target.clone();
        let moved = ok(self.fixture.mv_move(&self.first, generation, &target));
        moved["move"].clone()
    }

    /// The carried transcript's path under the target home.
    fn carried(&self) -> PathBuf {
        let id = Fixture::mv_session(&self.first);
        self.target_home
            .join("projects/fixture")
            .join(format!("{}.jsonl", id.as_str().unwrap()))
    }

    /// The move ends rolled back with the refusal `code`, and nothing was
    /// launched on the target: the source's generation is the only one
    /// started after the move began.
    fn rolled_back_without_the_target(&mut self, started: &Value, code: &str) {
        let (generation, tab) = (self.generation(), self.tab());
        self.fixture.mv_wait_generation(&tab, generation + 1);
        let source_file = self.fixture.transcript(&self.first);
        self.resume_confirmed(generation + 1, &source_file);
        let done = self.fixture.mv_wait(&started["move_id"], "failed");
        assert_eq!(done["outcome"], "rolled_back");
        assert_eq!(done["failure"]["code"], code);
        poll("the second launch", || {
            (self.claude.launches() >= 2).then_some(())
        });
        let launches = self.claude.launches.lock().unwrap();
        assert_eq!(launches.len(), 2);
        assert!(launches.iter().all(|launch| launch.config.is_none()));
    }

    fn resume_confirmed(&mut self, generation: u64, transcript: &Path) {
        let (tab, id) = (self.tab(), Fixture::mv_session(&self.first));
        self.fixture.mv_resumed(&tab, generation, &id, transcript);
    }

    fn unverify(&mut self, generation: u64) {
        let session = "018f0000-0000-7000-8000-0000000000aa";
        let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
        let mut line = recorded["statusline"].clone();
        line["session_id"] = json!(session);
        let tab = self.tab();
        self.fixture.mv_report(&tab, generation, None, line);
        assert_eq!(
            self.fixture.mv_tab(&tab)["agent"]["session"]["verification"],
            "unverified"
        );
    }
}

#[test]
fn a_verified_claude_limit_prompt_moves_automatically() {
    let Some((mut fixture, _)) = moving_with_resolve_hook(120_000, None) else {
        return;
    };
    let source = fixture.account();
    let (target, target_home) = fixture.mv_account("claude-second", "none");
    let first = fixture.start();
    fixture.verify(&first, "startup");
    fs::write(fixture.transcript(&first), "one\ntwo\n").unwrap();
    fixture.approve_automatic_copy(&target);
    ok(fixture.read(
        "account.project.set",
        json!({
            "project_id":fixture.project,"auto_move":true,"allowed":[{"account_id":target,"spend_cap":null}],
        }),
    ));
    fixture.mv_at_limit(&first);
    let id = poll("automatic Claude move", || {
        fixture.mv_row(
            "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
            [],
        )
    });
    let moved = fixture.mv_wait(&id, "verifying");
    assert_eq!(moved["from_account_id"], source);
    assert_eq!(moved["to_account_id"], target);
    assert_eq!(
        moved["evidence"]["signal"],
        "claude_stop_failure_rate_limit"
    );
    let tab = &first["terminal"]["id"];
    let session = Fixture::mv_session(&first);
    fixture.mv_wait_generation(tab, 2);
    let transcript = target_home
        .join("projects/fixture")
        .join(format!("{}.jsonl", session.as_str().unwrap()));
    fixture.mv_resumed(tab, 2, &session, &transcript);
    assert_eq!(fixture.mv_wait(&id, "done")["outcome"], "moved");
}

#[test]
fn automatic_move_records_every_skipped_claude_target_in_order() {
    let Some(mut setup) = at_limit() else { return };
    let mut allowed = Vec::new();
    let mut expected = Vec::new();
    for reason in [
        "home",
        "signed_out",
        "left_on_limit",
        "reading_full",
        "reading_unknown",
        "metered",
        "billing_route_unknown",
    ] {
        let (id, home) = setup.fixture.mv_account(
            &format!("claude-{reason}"),
            if reason == "metered" {
                "unknown"
            } else {
                "none"
            },
        );
        match reason {
            "home" => fs::remove_dir_all(home).unwrap(),
            "signed_out" => {
                setup.fixture.db().execute(
                    "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out') WHERE id = ?1",
                    [id.as_str().unwrap()],
                ).unwrap();
            }
            "left_on_limit" => {
                setup.fixture.db().execute(
                    "INSERT INTO account_departures (role_key, account_id, until) VALUES (?1, ?2, ?3)",
                    params![setup.first["role"]["id"].as_str(), id.as_str(), (unix_seconds() + 3600) * 1000],
                ).unwrap();
            }
            "reading_full" | "reading_unknown" => {
                let usage = if reason == "reading_full" {
                    Usage::Full
                } else {
                    Usage::Unreadable
                };
                setup.claude.usage.lock().unwrap().insert(home, usage);
            }
            "billing_route_unknown" => {
                fs::write(
                    home.join("settings.json"),
                    r#"{"apiKeyHelper":"fixture-helper"}"#,
                )
                .unwrap();
                let preview = ok(setup.fixture.read("account.move.preview", json!({
                    "terminal_id":setup.tab(),"expect_generation":setup.generation(),"to_account_id":id,
                })));
                assert_eq!(preview["billing_route_verified"], false);
            }
            _ => {}
        }
        allowed.push(json!({"account_id":id,"spend_cap":null}));
        expected.push(json!({"account_id":id,"reason":reason}));
    }
    ok(setup.fixture.read(
        "account.project.set",
        json!({
            "project_id":setup.fixture.project,"auto_move":true,"allowed":allowed,
        }),
    ));
    let skipped = poll("automatic move blocked", || {
        setup
            .fixture
            .mv_row("SELECT skipped FROM account_move_blocks", [])
    });
    assert_eq!(
        serde_json::from_str::<Value>(skipped.as_str().unwrap()).unwrap(),
        json!(expected)
    );
    assert_eq!(setup.fixture.mv_tab(&setup.tab())["generation"], 1);
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
    assert_eq!(setup.claude.launches(), 1);
}

#[test]
fn a_session_at_the_limit_prompt_moves_to_another_account() {
    let Some(mut setup) = at_limit() else { return };
    ok(setup.fixture.read(
        "account.project.set",
        json!({
            "project_id":setup.fixture.project,"auto_move":false,
            "allowed":[{"account_id":setup.target,"spend_cap":null}],
        }),
    ));
    // Leave two adapter ticks for an incorrectly enabled automatic move.
    std::thread::sleep(Duration::from_millis(550));
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_move_blocks", []),
        0
    );
    let (tab, id) = (setup.tab(), Fixture::mv_session(&setup.first));
    let generation = setup.generation();
    let op_id = Uuid::now_v7();
    let args = json!({
        "terminal_id":tab,"expect_generation":generation,"to_account_id":setup.target,
    });
    let reply = setup.fixture.write_id("account.move", args.clone(), op_id);
    let started = ok(reply.clone())["move"].clone();
    assert_eq!(started["state"], "waiting_turn_end");
    assert_eq!(started["trigger"], "manual");
    assert_eq!(started["from_account_id"], setup.source);
    assert_eq!(started["to_account_id"], setup.target);
    assert_eq!(started["vendor_session_id"], id);
    assert_eq!(
        started["evidence"]["signal"],
        "claude_stop_failure_rate_limit"
    );
    assert_eq!(started["role_id"], setup.first["role"]["id"]);
    // The same op_id answers with the same move, whatever it has done since.
    assert_eq!(
        ok(setup.fixture.write_id("account.move", args, op_id))["move"]["move_id"],
        started["move_id"]
    );

    let verifying = setup.fixture.mv_wait(&started["move_id"], "verifying");
    assert_eq!(verifying["outcome"], Value::Null);
    // The old generation ended without closing the tab, and the next one
    // runs on the target's home with the same session.
    setup.fixture.mv_wait_generation(&tab, generation + 1);
    let carried = setup.carried();
    assert_eq!(fs::read(&carried).unwrap(), b"one\ntwo\n");
    poll("the second launch", || {
        (setup.claude.launches() >= 2).then_some(())
    });
    let launches = setup.claude.launches.lock().unwrap();
    assert_eq!(launches.len(), 2);
    assert_eq!(launches[0].config, None);
    assert_eq!(
        launches[1].config.as_deref(),
        Some(setup.target_home.as_path())
    );
    let resume = launches[1]
        .args
        .iter()
        .position(|arg| arg == "--resume")
        .unwrap();
    assert_eq!(launches[1].args[resume + 1], id.as_str().unwrap());
    drop(launches);
    // The binding changes only in the `done` transaction.
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        setup.fixture.mv_count(
            "SELECT COUNT(*) FROM role_accounts WHERE role_id = ?1",
            [&role]
        ),
        0
    );
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );
    assert_eq!(
        setup.fixture.mv_tab(&tab)["accounts"][0]["account_id"],
        setup.target
    );

    setup.resume_confirmed(generation + 1, &carried);
    let done = setup.fixture.mv_wait(&started["move_id"], "done");
    assert_eq!(done["outcome"], "moved");
    assert_eq!(done["lost"], json!([]));
    assert_eq!(done["failure"], Value::Null);
    let binding = setup.fixture.mv_tab(&tab)["accounts"][0].clone();
    assert_eq!(binding["account_id"], setup.target);
    assert_eq!(binding["resolved_by"], "explicit");
    let saved = setup.fixture.mv_row(
        "SELECT account_id FROM role_accounts WHERE role_id = ?1",
        [&role],
    );
    assert_eq!(saved, Some(setup.target.clone()));
    let until = setup.fixture.db().query_row(
        "SELECT until FROM account_departures WHERE role_key = ?1 AND account_id = ?2",
        params![role, setup.source.as_str().unwrap()],
        |row| row.get::<_, i64>(0),
    );
    assert_eq!(until.unwrap(), setup.reset * 1000);
    let carried_record = setup
        .fixture
        .mv_row("SELECT carried FROM account_moves", [])
        .unwrap();
    let carried_record: Value = serde_json::from_str(carried_record.as_str().unwrap()).unwrap();
    assert_eq!(carried_record[0]["path"], json!(carried));
    assert_eq!(carried_record[0]["bytes"], 8);
    assert_eq!(carried_record[0]["sha256"].as_str().unwrap().len(), 64);
    // The source's own file stays where it was.
    assert_eq!(
        fs::read(setup.fixture.transcript(&setup.first)).unwrap(),
        b"one\ntwo\n"
    );
}

#[test]
fn a_session_that_is_not_idle_at_the_limit_prompt_is_refused_and_not_stopped() {
    let Some((mut fixture, _)) = moving(120_000) else {
        return;
    };
    fixture.account();
    let (target, _) = fixture.mv_account("claude-second", "none");
    let first = fixture.start();
    let generation = first["terminal"]["generation"].as_u64().unwrap();
    let tab = first["terminal"]["id"].clone();
    let id = Fixture::mv_session(&first);
    let project = fixture.project.clone();
    let set_auto = |fixture: &mut Fixture, auto_move| {
        ok(fixture.read(
            "account.project.set",
            json!({
                "project_id":project,"auto_move":auto_move,
                "allowed":[{"account_id":target,"spend_cap":null}],
            }),
        ));
    };
    set_auto(&mut fixture, true);
    let refused = |fixture: &mut Fixture| {
        let reply = fixture.mv_move(&first, generation, &target);
        failed(reply, "move_not_supported", false)["reason"].clone()
    };
    // No verified binding yet.
    assert_eq!(refused(&mut fixture), "no_session_id");
    fixture.verify(&first, "startup");
    // Waiting for input is not the limit prompt.
    assert_eq!(refused(&mut fixture), "not_at_limit");
    fixture.mv_report(
        &tab,
        generation,
        Some("UserPromptSubmit"),
        json!({"hook_event_name":"UserPromptSubmit","session_id":id}),
    );
    poll("running", || {
        (fixture.mv_tab(&tab)["agent"]["state"] == "running").then_some(())
    });
    assert_eq!(refused(&mut fixture), "not_idle");
    // A rate limit without the status line's full window is a short one.
    fixture.mv_report(
        &tab,
        generation,
        Some("StopFailure"),
        json!({"hook_event_name":"StopFailure","error":"rate_limit","session_id":id}),
    );
    poll("at_limit", || {
        (fixture.mv_tab(&tab)["agent"]["state"] == "at_limit").then_some(())
    });
    assert_eq!(refused(&mut fixture), "not_at_limit");
    // A usage limit whose wait may still run: no idle prompt confirmed.
    let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
    let mut line = recorded["statusline"].clone();
    line["session_id"] = id.clone();
    line["prompt_id"] = json!("limit");
    line["rate_limits"] =
        json!({"five_hour":{"used_percentage":100,"resets_at":unix_seconds() + 3_600}});
    fixture.mv_report(&tab, generation, None, line);
    poll("the usage limit", || {
        (fixture.mv_tab(&tab)["agent"]["limit"]["kind"] == "usage_limit").then_some(())
    });
    assert_eq!(refused(&mut fixture), "continuation_pending");
    // Nothing was stopped or recorded.
    assert_eq!(fixture.mv_tab(&tab)["state"], "running");
    assert_eq!(
        fixture.mv_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
    assert_eq!(
        fixture.mv_count("SELECT COUNT(*) FROM account_move_blocks", []),
        0
    );
    set_auto(&mut fixture, false);
    // Confirmed idle makes the same request admissible.
    fixture.mv_idle(&first);
    let moved = ok(fixture.mv_move(&first, generation, &target));
    assert_eq!(moved["move"]["state"], "waiting_turn_end");
}

/// The role left the target on a limit whose announced reset is ahead, and the target's own answer
/// shows room at the press: the reset was early, and the move by hand is admitted.
#[test]
fn a_hand_move_to_the_account_left_on_a_limit_is_admitted_on_room_shown_now() {
    let Some(mut setup) = at_limit() else { return };
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    let home = setup.target_home.clone();
    setup.claude.usage.lock().unwrap().insert(home, Usage::Room);
    setup
        .fixture
        .db()
        .execute(
            "INSERT INTO account_departures (role_key, account_id, until) VALUES (?1, ?2, ?3)",
            params![
                role,
                setup.target.as_str().unwrap(),
                (unix_seconds() + 3_600) * 1000
            ],
        )
        .unwrap();
    assert_eq!(setup.start_move()["state"], "waiting_turn_end");
}

#[test]
fn a_target_that_fails_the_admission_rule_is_refused_with_its_reason() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    let source = setup.source.clone();
    let refuse = |setup: &mut Setup, to: &Value| {
        let reply = setup.fixture.mv_move(&setup.first, generation, to);
        assert_eq!(reply["ok"], false, "{reply}");
        reply
    };

    let reply = refuse(&mut setup, &source);
    assert_eq!(reply["error"]["code"], "invalid_argument");
    assert_eq!(reply["error"]["details"]["reason"], "same_account");
    let reply = refuse(&mut setup, &json!(Uuid::now_v7().to_string()));
    assert_eq!(reply["error"]["code"], "not_found");

    // Metered: the owner has not said the plan has no overage.
    let (unknown, _) = setup.fixture.mv_account("claude-unknown", "unknown");
    let reply = refuse(&mut setup, &unknown);
    let details = failed(reply, "metered_target", false);
    assert_eq!(details["account_id"], unknown);
    assert_eq!(details["missing"], json!(["enforced_cap", "confirm_spend"]));
    // Metered: the client reports an API key for a home that says no overage.
    setup
        .claude
        .method
        .lock()
        .unwrap()
        .insert(setup.target_home.clone(), "api_key");
    let target = setup.target.clone();
    let reply = refuse(&mut setup, &target);
    assert_eq!(
        failed(reply, "metered_target", false)["account_id"],
        setup.target
    );
    setup.claude.method.lock().unwrap().clear();

    // A reading at the limit, and one that cannot be read at all.
    let home = setup.target_home.clone();
    setup
        .claude
        .usage
        .lock()
        .unwrap()
        .insert(home.clone(), Usage::Full);
    let reply = refuse(&mut setup, &target);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    assert_eq!(
        skipped,
        json!({"account_id":setup.target,"reason":"reading_full"})
    );
    setup
        .claude
        .usage
        .lock()
        .unwrap()
        .insert(home.clone(), Usage::Unreadable);
    let reply = refuse(&mut setup, &target);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    assert_eq!(skipped["reason"], "reading_full");

    // The role left the target on a limit that has not reset.
    setup
        .claude
        .usage
        .lock()
        .unwrap()
        .insert(home.clone(), Usage::Full);
    setup
        .fixture
        .db()
        .execute(
            "INSERT INTO account_departures (role_key, account_id, until) VALUES (?1, ?2, ?3)",
            params![
                role,
                target.as_str().unwrap(),
                (unix_seconds() + 3_600) * 1000
            ],
        )
        .unwrap();
    let reply = refuse(&mut setup, &target);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    assert_eq!(skipped["reason"], "left_on_limit");
    setup
        .fixture
        .db()
        .execute("DELETE FROM account_departures", [])
        .unwrap();

    // No refusal stopped the session or recorded a move.
    assert_eq!(setup.fixture.mv_tab(&setup.tab())["state"], "running");
    assert_eq!(setup.claude.launches(), 1);
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
}

/// The page tells a lost sign-in from a folder in which nobody is signed in. A move does not.
#[test]
fn a_target_without_a_sign_in_is_refused_in_either_state() {
    let Some(mut setup) = at_limit() else { return };
    let (target, home) = (setup.target.clone(), setup.target_home.clone());
    let generation = setup.generation();
    let asked = setup.claude.probes(&home);
    for state in ["signed_out", "expired"] {
        let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2";
        let changed = setup
            .fixture
            .db()
            .execute(stored, params![state, target.as_str().unwrap()]);
        assert_eq!(changed.unwrap(), 1);
        let reply = setup.fixture.mv_move(&setup.first, generation, &target);
        let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
        assert_eq!(
            skipped,
            json!({"account_id": target, "reason": "signed_out"}),
            "{state}"
        );
    }
    assert_eq!(setup.claude.probes(&home), asked);
    assert_eq!(setup.fixture.mv_tab(&setup.tab())["state"], "running");
    assert_eq!(setup.claude.launches(), 1);
}

#[test]
fn a_target_over_its_ceiling_or_the_projects_share_is_refused() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let target = setup.target.clone();
    // The reading of the target is 25%: a ceiling of 20% is reached.
    setup.fixture.read_ceiling(&target, json!(20));
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    let details = failed(reply, "account_unusable", false);
    assert_eq!(details["reason"], "ceiling_reached");
    assert_eq!(details["account_id"], target);
    setup.fixture.read_ceiling(&target, Value::Null);

    // The project's weighted use of the target is all of it: 25% against 10%.
    let project = setup.fixture.project.clone();
    setup.fixture.mv_usage(&target, &project, 10);
    // Another project used the source, or the share would stop the session there too.
    let source = setup.source.clone();
    setup.fixture.mv_usage(&source, "fixture-other", 10);
    ok(setup.fixture.read(
        "account.project.set",
        json!({"project_id":project,"auto_move":false,"allowed":[],"limit_share_percent":10}),
    ));
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    let details = failed(reply, "account_unusable", false);
    assert_eq!(details["reason"], "share_reached");
    assert_eq!(details["limit_percent"], 10);
    assert_eq!(setup.fixture.mv_tab(&setup.tab())["state"], "running");
    assert_eq!(setup.claude.launches(), 1);
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_moves", []),
        0
    );
}

impl Fixture {
    fn read_ceiling(&mut self, account: &Value, percent: Value) {
        ok(self.read(
            "account.update",
            json!({"account_id":account,"limit_ceiling_percent":percent}),
        ));
    }

    /// Weighted use of a project on the account in the current hour.
    fn mv_usage(&self, account: &Value, project: &str, input_tokens: i64) {
        let hour = unix_seconds() / 3600 * 3_600_000;
        self.db().execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id, role_id,
               client, account_id, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
             VALUES (?1, 1, '', 'fixture-model', ?2, ?3, 'fixture-role', 'claude_code', ?4, ?5, 0, 0, 0, 'transcript')",
            params![Uuid::now_v7().to_string(), hour, project, account.as_str().unwrap(), input_tokens],
        ).unwrap();
    }

    /// Store a reading of `account` the way the readers do.
    fn mv_stale_reading(&self, account: &Value, age_seconds: i64) {
        self.mv_reading(account, 10, age_seconds);
    }

    fn mv_reading(&self, account: &Value, used: u8, age_seconds: i64) {
        let full = used == 100;
        let reading = json!({
            "source":"claude_usage_command","read_at":rfc3339(unix_seconds() - age_seconds),
            "verdict":if full { "full" } else { "room" },
            "windows":[{"name":"five_hour","used_percent":used,"resets_at":rfc3339(unix_seconds() + 3_600),
                        "window_minutes":null,"reached":full}],
        });
        self.db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)
                 ON CONFLICT (account_id) DO UPDATE SET reading = excluded.reading",
                params![account.as_str().unwrap(), reading.to_string()],
            )
            .unwrap();
    }
}

/// Several starts in a row can bring the service to refuse the numbers for some minutes. The client
/// still names the plan, and the stored reading alone says whether there is room.
#[test]
fn without_new_numbers_a_target_goes_by_its_stored_reading() {
    let Some(mut setup) = at_limit() else { return };
    let (target, home) = (setup.target.clone(), setup.target_home.clone());
    let generation = setup.generation();
    setup.claude.says(&home, Usage::Refused);
    let ran = setup.claude.statuses(&home);
    let of_minutes = |age: i64| age * 60;
    for (used, age, reason) in [(10, 8, "reading_unknown"), (100, 3, "reading_full")] {
        setup.fixture.mv_reading(&target, used, of_minutes(age));
        let reply = setup.fixture.mv_move(&setup.first, generation, &target);
        let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
        assert_eq!(skipped["reason"], reason, "{used}% of {age} minutes ago");
        assert_eq!(setup.claude.statuses(&home), ran, "{reason}");
    }
    setup.fixture.mv_reading(&target, 10, of_minutes(3));
    let started = setup.start_move();
    assert_eq!(started["state"], "waiting_turn_end");
    assert!(setup.claude.statuses(&home) > ran);
}

#[test]
fn a_copy_that_is_newer_than_the_stored_reading_counts_for_a_move() {
    let Some(mut setup) = at_limit() else { return };
    setup.claude.says(&setup.target_home, Usage::Copy);
    setup.fixture.mv_reading(&setup.target, 10, 8 * 60);
    assert_eq!(setup.start_move()["state"], "waiting_turn_end");
}

/// A client without an answer can be renewing the sign-in. So nothing runs beside it, and the room
/// that a stored reading still shows does not count.
#[test]
fn a_move_by_hand_to_an_account_with_a_silent_client_is_refused() {
    let lines = "move_confirm_ms = 120000\nvendor_command_timeout_ms = 3000\n";
    let Some(mut setup) = at_limit_in(moving_with(lines.into(), None)) else {
        return;
    };
    let (target, home) = (setup.target.clone(), setup.target_home.clone());
    let generation = setup.generation();
    setup.fixture.mv_reading(&target, 10, 3 * 60);
    let ran = setup.claude.statuses(&home);
    let hold = setup.claude.hold(&home, Held::Usage);
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    let refused = json!({"account_id": target, "reason": "reading_unknown"});
    assert_eq!(skipped, refused);
    assert!(hold.reached(), "the client was asked");
    assert_eq!(setup.claude.statuses(&home), ran);
    assert_eq!(setup.fixture.mv_tab(&setup.tab())["state"], "running");
    assert_eq!(setup.claude.launches(), 1);
    hold.release();
}

/// The client that answered from its copy can still be renewing the sign-in, and ends soon.
#[test]
fn a_move_by_hand_waits_for_a_client_that_can_be_renewing_the_sign_in() {
    let Some(mut setup) = at_limit() else { return };
    let home = setup.target_home.clone();
    let ran = setup.claude.statuses(&home);
    setup.claude.says(&home, Usage::Renewing);
    setup.fixture.mv_reading(&setup.target, 10, 8 * 60);
    assert_eq!(setup.start_move()["state"], "waiting_turn_end");
    assert!(setup.claude.statuses(&home) > ran);
    assert!(!setup.claude.beside.load(Atomic::SeqCst));
}

#[test]
fn a_stale_reading_of_the_target_is_read_again_before_the_move() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let target = setup.target.clone();
    // A reading from an hour ago says room, and the client says full now.
    setup.fixture.mv_stale_reading(&target, 3_600);
    let home = setup.target_home.clone();
    setup
        .claude
        .usage
        .lock()
        .unwrap()
        .insert(home.clone(), Usage::Full);
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    assert_eq!(skipped["reason"], "reading_full");
    assert!(setup.claude.probes(&home) >= 1);
    // The same stale reading with a client that cannot be read: unknown, not room.
    setup.fixture.mv_stale_reading(&target, 3_600);
    setup
        .claude
        .usage
        .lock()
        .unwrap()
        .insert(home.clone(), Usage::Unreadable);
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    let skipped = failed(reply, "no_move_target", false)["skipped"].clone();
    assert_eq!(skipped["reason"], "reading_unknown");
    // A client that reads room admits the move on the fresh reading.
    setup.fixture.mv_stale_reading(&target, 3_600);
    setup
        .claude
        .usage
        .lock()
        .unwrap()
        .insert(home.clone(), Usage::Room);
    let before = setup.claude.probes(&home);
    let started = setup.start_move();
    assert_eq!(started["state"], "waiting_turn_end");
    assert!(setup.claude.probes(&home) > before);
}

#[test]
fn a_target_home_with_another_file_for_the_session_is_refused_before_the_stop() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let target = setup.target.clone();
    let id = Fixture::mv_session(&setup.first);
    let name = format!("{}.jsonl", id.as_str().unwrap());
    // The same id at another path of the target home.
    fs::create_dir_all(setup.target_home.join("projects/elsewhere")).unwrap();
    fs::write(
        setup.target_home.join("projects/elsewhere").join(&name),
        "x\n",
    )
    .unwrap();
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    assert_eq!(
        failed(reply, "move_not_supported", false)["reason"],
        "history_conflict"
    );
    fs::remove_dir_all(setup.target_home.join("projects/elsewhere")).unwrap();
    // The same path with a file that is not a prefix of the source.
    fs::create_dir_all(setup.target_home.join("projects/fixture")).unwrap();
    fs::write(setup.carried(), "other\n").unwrap();
    let reply = setup.fixture.mv_move(&setup.first, generation, &target);
    assert_eq!(
        failed(reply, "move_not_supported", false)["reason"],
        "history_conflict"
    );
    assert_eq!(setup.fixture.mv_tab(&setup.tab())["state"], "running");
    assert_eq!(setup.claude.launches(), 1);
    // An earlier state of the same session is replaced by the carry.
    fs::write(setup.carried(), "one\n").unwrap();
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    assert_eq!(fs::read(setup.carried()).unwrap(), b"one\ntwo\n");
}

#[test]
fn a_move_blocks_a_second_move_and_a_relaunch_of_its_role() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let current = generation + 1;
    let tab = setup.tab();
    let target = setup.target.clone();
    let reply = setup.fixture.mv_move(&setup.first, current, &target);
    assert_eq!(
        failed(reply, "move_in_progress", false)["move_id"],
        started["move_id"]
    );
    let relaunch = setup.fixture.write(
        "agent.relaunch",
        json!({
            "role_id":setup.first["role"]["id"],"expect_generation":current,"session":"new",
        }),
    );
    assert_eq!(failed(relaunch, "conflict", false)["state"], "moving");
    // A start of the role is refused as well, whatever state its tab is in.
    let args = setup.fixture.start_args();
    let start = setup.fixture.write("agent.start", args);
    assert_eq!(failed(start, "conflict", false)["state"], "moving");
    assert_eq!(setup.fixture.mv_tab(&tab)["generation"], current);
}

#[test]
fn a_move_keeps_the_tabs_input_out_until_it_ends() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let (tab, current) = (setup.tab(), generation + 1);
    let mut typist = Typist::attach(&setup.fixture, &tab);
    // Text typed now would be lost if the target had to be stopped for a rollback.
    let refused = typist.type_text(&setup.fixture, current, "draft");
    assert_eq!(failed(refused, "conflict", false)["state"], "moving");
    let carried = setup.carried();
    setup.resume_confirmed(current, &carried);
    setup.fixture.mv_wait(&started["move_id"], "done");
    // The move's record says `done` a moment before its thread lets go of the
    // tab: until then the refusal is the same, and it is retryable.
    poll("the tab to take input again", || {
        let reply = typist.type_text(&setup.fixture, current, "next");
        if reply["ok"] == true {
            return Some(());
        }
        assert_eq!(failed(reply, "conflict", false)["state"], "moving");
        None
    });
}

#[test]
fn a_transcript_the_resumed_generation_does_not_use_rolls_the_move_back() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let tab = setup.tab();
    // The client reports the source home's file, not the carried copy.
    let source_file = setup.fixture.transcript(&setup.first);
    setup.resume_confirmed(generation + 1, &source_file);
    // The rollback starts the source account's generation again.
    setup.fixture.mv_wait_generation(&tab, generation + 2);
    poll("the third launch", || {
        (setup.claude.launches() >= 3).then_some(())
    });
    {
        let launches = setup.claude.launches.lock().unwrap();
        assert_eq!(launches.len(), 3);
        assert_eq!(launches[2].config, None);
        assert!(launches[2].args.contains(&"--resume".to_owned()));
    }
    setup.resume_confirmed(generation + 2, &source_file);
    let done = setup.fixture.mv_wait(&started["move_id"], "failed");
    assert_eq!(done["outcome"], "rolled_back");
    assert_eq!(done["lost"], json!([]));
    assert_eq!(done["failure"]["code"], "not_resumable");
    // The tab shows the source again, and nothing else changed.
    let listed = setup.fixture.mv_tab(&tab);
    assert_eq!(listed["state"], "running");
    assert_eq!(listed["accounts"][0]["account_id"], setup.source);
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        setup.fixture.mv_count(
            "SELECT COUNT(*) FROM role_accounts WHERE role_id = ?1",
            [&role]
        ),
        0
    );
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );
    // The role runs again, so the next move is a new request.
    assert_eq!(
        setup.fixture.mv_count(
            "SELECT COUNT(*) FROM account_moves WHERE finished_at IS NULL",
            []
        ),
        0
    );
}

#[test]
fn a_move_whose_confirmations_never_come_ends_old_lost_with_the_tab_exited() {
    let Some((mut fixture, claude)) = moving(400) else {
        return;
    };
    let source = fixture.account();
    let (target, _) = fixture.mv_account("claude-second", "none");
    let first = fixture.start();
    fixture.verify(&first, "startup");
    fs::write(fixture.transcript(&first), "one\n").unwrap();
    fixture.mv_at_limit(&first);
    let generation = first["terminal"]["generation"].as_u64().unwrap();
    let tab = first["terminal"]["id"].clone();
    let started = ok(fixture.mv_move(&first, generation, &target))["move"].clone();
    // Neither the target's generation nor the rollback's is ever confirmed.
    let done = fixture.mv_wait(&started["move_id"], "failed");
    assert_eq!(done["outcome"], "old_lost");
    assert_eq!(done["failure"]["code"], "timeout");
    assert_eq!(done["failure"]["details"]["what"], "confirm");
    assert_eq!(claude.launches(), 3);
    poll("the tab to end", || {
        (fixture.mv_tab(&tab)["state"] == "exited").then_some(())
    });
    assert_eq!(fixture.mv_tab(&tab)["accounts"][0]["account_id"], source);
    assert_eq!(
        fixture.mv_count("SELECT COUNT(*) FROM role_accounts", []),
        0
    );
    assert_eq!(
        fixture.mv_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );
}

#[test]
fn closing_the_role_during_a_move_ends_it_interrupted_without_a_rollback() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let tab = setup.tab();
    let current = generation + 1;
    ok(setup.fixture.write(
        "agent.stop",
        json!({"role_id":setup.first["role"]["id"],"expect_generation":current}),
    ));
    let done = setup.fixture.mv_wait(&started["move_id"], "failed");
    assert_eq!(done["outcome"], Value::Null);
    assert_eq!(done["failure"]["code"], "interrupted");
    assert_eq!(done["failure"]["details"]["phase"], "verifying");
    assert_eq!(setup.fixture.mv_tab(&tab)["state"], "exited");
    // Nothing started after the close, and nothing was bound.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(setup.claude.launches(), 2);
    assert_eq!(setup.fixture.mv_tab(&tab)["generation"], current);
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        setup.fixture.mv_count(
            "SELECT COUNT(*) FROM role_accounts WHERE role_id = ?1",
            [&role]
        ),
        0
    );
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );
}

#[test]
fn a_crash_while_the_target_is_confirmed_leaves_the_old_binding_and_the_move_interrupted() {
    let Some(mut setup) = at_limit() else { return };
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let tab = setup.tab();
    setup.fixture.mv_restart();
    let moved = setup.fixture.mv_get(&started["move_id"]);
    assert_eq!(moved["state"], "failed");
    assert_eq!(moved["outcome"], Value::Null);
    assert_eq!(moved["failure"]["code"], "interrupted");
    assert_eq!(moved["failure"]["details"]["phase"], "verifying");
    let listed = setup.fixture.mv_tab(&tab);
    assert_eq!(listed["state"], "lost");
    // The recovery pins the source as the role's account (accounts.md 5.4).
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        setup.fixture.mv_row(
            "SELECT account_id FROM role_accounts WHERE role_id = ?1",
            [&role]
        ),
        Some(setup.source.clone())
    );
    assert_eq!(
        setup
            .fixture
            .mv_count("SELECT COUNT(*) FROM account_departures", []),
        0
    );
    // A new move is possible: nothing is left running.
    assert_eq!(
        setup.fixture.mv_count(
            "SELECT COUNT(*) FROM account_moves WHERE finished_at IS NULL",
            []
        ),
        0
    );
}

#[test]
fn a_crash_in_each_state_of_a_move_settles_it_as_interrupted() {
    let Some((mut fixture, _)) = moving(120_000) else {
        return;
    };
    let source = fixture.account();
    let (target, _) = fixture.mv_account("claude-second", "none");
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let tab = first["terminal"]["id"].as_str().unwrap().to_owned();
    let states = [
        "waiting_turn_end",
        "stopping",
        "preparing",
        "starting",
        "verifying",
        "rolling_back",
    ];
    let (from, to) = (source.clone(), target.clone());
    let state_dir = fixture.state.join("ade.sqlite3");
    let inserted = tab.clone();
    fixture.recover(&first, false, move || {
        let db = Connection::open(state_dir).unwrap();
        for state in states {
            Fixture::mv_insert(&db, &inserted, &format!("role-{state}"), &from, &to, state);
        }
    });
    let rows: Vec<(String, Option<String>, String, String, bool)> = {
        let db = fixture.db();
        let mut statement = db
            .prepare(
                "SELECT state, outcome, json_extract(failure, '$.code'),
                        json_extract(failure, '$.details.phase'), finished_at IS NOT NULL
                 FROM account_moves ORDER BY role_key",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(rows.len(), states.len());
    let mut phases: Vec<String> = rows.iter().map(|row| row.3.clone()).collect();
    phases.sort();
    let mut expected: Vec<String> = states.iter().map(|state| (*state).to_owned()).collect();
    expected.sort();
    assert_eq!(phases, expected);
    for (state, outcome, code, _, finished) in rows {
        assert_eq!(state, "failed");
        assert_eq!(outcome, None);
        assert_eq!(code, "interrupted");
        assert!(finished);
    }
    // The crash ended the tab, and the old binding stays.
    let listed = fixture.mv_tab(&first["terminal"]["id"]);
    assert_eq!(listed["state"], "lost");
    assert_eq!(listed["accounts"][0]["account_id"], source);
}

#[test]
fn a_target_made_metered_while_the_move_runs_is_never_spawned() {
    let Some(mut setup) = at_limit() else { return };
    // The admission's own questions go through: they come before the move is stored. The next one
    // is the move's, right before it would stop the source.
    let (claude, home) = (setup.claude.clone(), setup.target_home.clone());
    let db = setup.fixture.db();
    let mut hold = claude.hold(&home, Held::Usage);
    let asked = std::thread::spawn(move || {
        loop {
            poll("a question to the target", || hold.reached().then_some(()));
            let moves: i64 = db
                .query_row("SELECT COUNT(*) FROM account_moves", [], |row| row.get(0))
                .unwrap();
            if moves > 0 {
                return hold;
            }
            let next = claude.hold(&home, Held::Usage);
            hold.release();
            hold = next;
        }
    });
    let started = setup.start_move();
    let hold = asked.join().unwrap();
    // The owner says the plan has charges beyond its limit, while it is read.
    let target = setup.target.clone();
    ok(setup.fixture.read(
        "account.update",
        json!({"account_id":target,"overage":"unknown"}),
    ));
    hold.release();
    // The move ends there: nothing starts on the target, and the source goes on untouched.
    let done = setup.fixture.mv_wait(&started["move_id"], "failed");
    assert_eq!(done["failure"]["code"], "metered_target", "{done}");
    assert!(done["outcome"].is_null(), "{done}");
    let (generation, tab) = (setup.generation(), setup.tab());
    let listed = setup.fixture.mv_tab(&tab);
    assert_eq!(listed["state"], "running");
    assert_eq!(listed["generation"], generation);
    assert_eq!(listed["accounts"][0]["account_id"], setup.source);
    let mut typist = Typist::attach(&setup.fixture, &tab);
    poll("the input of the tab", || {
        let typed = typist.type_text(&setup.fixture, generation, "draft");
        (typed["ok"] == true).then_some(())
    });
    assert_eq!(setup.claude.launches(), 1);
}

#[test]
fn a_target_made_metered_during_the_launch_planning_is_never_spawned() {
    let Some(mut setup) = at_limit() else { return };
    let started = setup.start_move();
    // The launch's own probe of the client's version runs after the move's
    // check and without the store's lock held. It runs in the base
    // environment, so the fake sees the client's default home.
    let default_home = setup.fixture.account_home.clone();
    let hold = setup.claude.hold(&default_home, Held::Version);
    poll("the launch planning", || hold.reached().then_some(()));
    let target = setup.target.clone();
    ok(setup.fixture.read(
        "account.update",
        json!({"account_id":target,"overage":"unknown"}),
    ));
    hold.release();
    setup.rolled_back_without_the_target(&started, "metered_target");
}

/// Event: Claude Code's settings change between a move's check and its launch. The rollback asks
/// for the same full access, so it is refused as well where the source's settings forbid it.
#[test]
fn settings_that_forbid_full_access_during_the_launch_planning_end_the_move() {
    for source_forbids in [false, true] {
        let Some(mut setup) = at_limit() else { return };
        let role = setup.first["role"]["id"].clone();
        ok(setup.fixture.read(
            "role.set_profile",
            json!({"role_id":role,"permission":"full"}),
        ));
        let started = setup.start_move();
        let default_home = setup.fixture.account_home.clone();
        let hold = setup.claude.hold(&default_home, Held::Version);
        poll("the launch planning", || hold.reached().then_some(()));
        let mut homes = vec![setup.target_home.clone()];
        if source_forbids {
            homes.push(default_home);
        }
        for home in homes {
            fs::write(
                home.join("settings.json"),
                r#"{"permissions":{"disableBypassPermissionsMode":"disable"}}"#,
            )
            .unwrap();
        }
        hold.release();
        let blocked = json!({"what":"permission_profile_blocked","client":"claude_code"});
        if source_forbids {
            let done = setup.fixture.mv_wait(&started["move_id"], "failed");
            assert_eq!(done["outcome"], "old_lost");
            assert_eq!(done["failure"]["code"], "unsupported");
            assert_eq!(done["failure"]["details"], blocked, "{done}");
            let tab = setup.tab();
            poll("the tab to end", || {
                (setup.fixture.mv_tab(&tab)["state"] == "exited").then_some(())
            });
            let source = setup.source.clone();
            assert_eq!(
                setup.fixture.mv_tab(&tab)["accounts"][0]["account_id"],
                source
            );
            assert_eq!(setup.claude.launches(), 1);
        } else {
            setup.rolled_back_without_the_target(&started, "unsupported");
            let done = setup.fixture.mv_wait(&started["move_id"], "failed");
            assert_eq!(done["failure"]["details"], blocked, "{done}");
            let launches = setup.claude.launches.lock().unwrap();
            let flag = ["--permission-mode", "bypassPermissions"];
            assert!(launches[1].args.windows(2).any(|pair| pair == flag));
        }
    }
}

#[test]
fn automatic_move_rechecks_the_billing_route_after_launch_planning() {
    let Some(mut setup) = at_limit() else { return };
    let default_home = setup.fixture.account_home.clone();
    let hold = setup.claude.hold(&default_home, Held::Version);
    setup.fixture.approve_automatic_copy(&setup.target);
    ok(setup.fixture.read(
        "account.project.set",
        json!({
            "project_id":setup.fixture.project,"auto_move":true,
            "allowed":[{"account_id":setup.target,"spend_cap":null}],
        }),
    ));
    poll("the launch planning", || hold.reached().then_some(()));
    fs::write(
        setup.target_home.join("settings.json"),
        r#"{"apiKeyHelper":"fixture-helper"}"#,
    )
    .unwrap();
    let id = setup
        .fixture
        .mv_row(
            "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
            [],
        )
        .unwrap();
    hold.release();
    setup.rolled_back_without_the_target(&json!({"move_id":id}), "no_move_target");
    assert_eq!(
        setup.fixture.mv_wait(&id, "failed")["failure"]["details"]["skipped"]["reason"],
        "billing_route_unknown"
    );
}

/// Event: right before the start on the target it becomes known that a key pays there, or that nobody
/// knows of extra charges past its plan. Only the second is told as charges.
#[test]
fn automatic_move_names_a_key_that_shows_during_the_launch_planning() {
    for (change, code) in [
        (
            "sign_in = json_set(sign_in, '$.method', 'api_key')",
            "no_move_target",
        ),
        ("overage = 'unknown'", "metered_target"),
    ] {
        let Some(mut setup) = at_limit() else { return };
        let default_home = setup.fixture.account_home.clone();
        let hold = setup.claude.hold(&default_home, Held::Version);
        setup.fixture.approve_automatic_copy(&setup.target);
        ok(setup.fixture.read(
            "account.project.set",
            json!({
                "project_id":setup.fixture.project,"auto_move":true,
                "allowed":[{"account_id":setup.target,"spend_cap":null}],
            }),
        ));
        poll("the launch planning", || hold.reached().then_some(()));
        let change = format!("UPDATE accounts SET {change} WHERE id = ?1");
        let changed = (setup.fixture.db()).execute(&change, [setup.target.as_str()]);
        assert_eq!(changed.unwrap(), 1);
        let id = setup
            .fixture
            .mv_row(
                "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
                [],
            )
            .unwrap();
        hold.release();
        setup.rolled_back_without_the_target(&json!({"move_id":id}), code);
        let failure = setup.fixture.mv_wait(&id, "failed")["failure"].clone();
        println!("{code}: {failure}");
        if code == "no_move_target" {
            let reason = &failure["details"]["skipped"]["reason"];
            assert_eq!(reason, "billing_route_unknown", "{failure}");
        }
    }
}

#[test]
fn input_is_refused_as_moving_while_the_source_has_ended_and_the_target_has_not_started() {
    let Some(mut setup) = at_limit() else { return };
    let generation = setup.generation();
    // A control stream of the source generation, attached while it runs.
    let tab = setup.tab();
    let mut typist = Typist::attach(&setup.fixture, &tab);
    let started = setup.start_move();
    // The move holds at the planning of the target's launch: the source is stopped.
    let default_home = setup.fixture.account_home.clone();
    let hold = setup.claude.hold(&default_home, Held::Version);
    poll("the launch planning", || hold.reached().then_some(()));
    let refused = typist.type_text(&setup.fixture, generation, "draft");
    assert_eq!(failed(refused, "conflict", false)["state"], "moving");
    hold.release();
    setup.fixture.mv_wait_generation(&tab, generation + 1);
    let carried = setup.carried();
    setup.resume_confirmed(generation + 1, &carried);
    setup.fixture.mv_wait(&started["move_id"], "done");
}

#[test]
fn a_binding_unverified_after_the_resume_hook_rolls_the_move_back() {
    let pause = Arc::new(Mutex::new(None::<(mpsc::Sender<()>, mpsc::Receiver<()>)>));
    let launch_pause = pause.clone();
    let Some(mut setup) = at_limit_with_resolve_hook(Some(Arc::new(move |name, env| {
        if name == "claude" && env.get(OsStr::new("ADE_PROJECT_ID")).is_some() {
            let channels = launch_pause.lock().unwrap().take();
            if let Some((reached, release)) = channels {
                let _ = reached.send(());
                let _ = release.recv();
            }
        }
    }))) else {
        return;
    };
    let (generation, tab) = (setup.generation(), setup.tab());
    setup
        .fixture
        .db()
        .execute(
            "UPDATE projects SET agent_mode = 'team' WHERE id = ?1",
            [&setup.fixture.project],
        )
        .unwrap();
    let mut sibling = setup.fixture.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["agents", "accounts"]);
    setup.fixture.core.write(&mut *sibling, &greeting);
    assert_eq!(setup.fixture.core.read(&mut *sibling)["t"], "welcome");

    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let current = generation + 1;

    // Keep the concurrent launch, but planning no longer holds the project lock.
    let (reached, planning) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    *pause.lock().unwrap() = Some((reached, resume));
    setup.fixture.core.write(
        &mut *sibling,
        &json!({"t":"req","id":20,"op":"agent.start","op_id":Uuid::now_v7(),"args":{
            "project_id":setup.fixture.project,"role":{"key":"sibling","title":"Sibling"},
            "client":"claude_code","account_id":setup.target,
        }}),
    );
    planning
        .recv_timeout(BOUND)
        .expect("the sibling's launch planning");
    // This resume has no ownership prompt. Once verifying, the move first
    // checks the live process with the adapter snapshot read from the hook.
    // Let the second report land before the move can enter done.
    let (seen, snapshot) = mpsc::channel();
    let (commit, proceed) = mpsc::channel();
    let once = Mutex::new(Some((seen, proceed)));
    setup.fixture.machine.before_try_wait(move || {
        if std::thread::current().name() == Some("account-move")
            && let Some((seen, proceed)) = once.lock().unwrap().take()
        {
            seen.send(()).unwrap();
            proceed.recv_timeout(BOUND).expect("the second report");
        }
    });
    let carried = setup.carried();
    setup.resume_confirmed(current, &carried);
    assert_eq!(
        setup.fixture.mv_tab(&tab)["agent"]["session"]["verification"],
        "verified"
    );
    snapshot.recv_timeout(BOUND).expect("the first proof read");
    setup.unverify(current);
    commit.send(()).unwrap();
    release.send(()).unwrap();
    ok(setup.fixture.core.read(&mut *sibling));

    // The target does not count as moved: the source resumes in its place.
    setup.fixture.mv_wait(&started["move_id"], "rolling_back");
    setup.fixture.mv_wait_generation(&tab, current + 1);
    let source_file = setup.fixture.transcript(&setup.first);
    setup.resume_confirmed(current + 1, &source_file);
    let done = setup.fixture.mv_wait(&started["move_id"], "failed");
    assert_eq!(done["outcome"], "rolled_back");
    assert_eq!(done["failure"]["code"], "not_resumable");
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        setup.fixture.mv_count(
            "SELECT COUNT(*) FROM role_accounts WHERE role_id = ?1",
            [&role]
        ),
        0
    );
    assert_eq!(
        setup.fixture.mv_tab(&tab)["accounts"][0]["account_id"],
        setup.source
    );
}

#[test]
fn a_binding_unverified_after_the_move_commits_keeps_the_target_account() {
    let Some(mut setup) = at_limit() else { return };
    let (current, tab) = (setup.generation() + 1, setup.tab());
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let carried = setup.carried();
    setup.resume_confirmed(current, &carried);
    setup.fixture.mv_wait(&started["move_id"], "done");

    setup.unverify(current);
    assert_eq!(
        setup.fixture.mv_get(&started["move_id"])["outcome"],
        "moved"
    );
    let listed = setup.fixture.mv_tab(&tab);
    assert_eq!(listed["generation"], current);
    assert_eq!(listed["state"], "running");
    assert_eq!(listed["accounts"][0]["account_id"], setup.target);
}

#[test]
fn the_departure_keeps_the_reset_the_adapter_reported_at_admission() {
    let Some(mut setup) = at_limit() else { return };
    let (generation, tab) = (setup.generation(), setup.tab());
    // Another session on the account updated its reading, and the reached
    // window is not in it: only the adapter's limit still names the reset.
    setup
        .fixture
        .db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [setup.source.as_str().unwrap()],
        )
        .unwrap();
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    setup.fixture.mv_wait_generation(&tab, generation + 1);
    let carried = setup.carried();
    setup.resume_confirmed(generation + 1, &carried);
    setup.fixture.mv_wait(&started["move_id"], "done");
    let role = setup.first["role"]["id"].as_str().unwrap().to_owned();
    let until = setup.fixture.db().query_row(
        "SELECT until FROM account_departures WHERE role_key = ?1 AND account_id = ?2",
        params![role, setup.source.as_str().unwrap()],
        |row| row.get::<_, Option<i64>>(0),
    );
    assert_eq!(until.unwrap(), Some(setup.reset * 1000));
}

#[test]
fn a_resume_after_a_crash_in_the_move_runs_on_the_source_whatever_the_default_is() {
    let Some(mut setup) = at_limit() else { return };
    let (generation, tab) = (setup.generation(), setup.tab());
    // The owner makes the target the default while the role runs on the source.
    let target = setup.target.clone();
    ok(setup
        .fixture
        .read("account.set_default", json!({"account_id":target})));
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    setup.fixture.mv_restart();
    assert_eq!(setup.fixture.mv_tab(&tab)["state"], "lost");
    let first = setup.first.clone();
    let resumed = setup.fixture.relaunch(
        &first,
        "resume",
        json!({"expect_generation":generation + 1}),
    );
    ok(resumed);
    poll("the third launch", || {
        (setup.claude.launches() >= 3).then_some(())
    });
    let launches = setup.claude.launches.lock().unwrap();
    let last = launches.last().unwrap();
    assert!(last.args.contains(&"--resume".to_owned()));
    // The client's default home is the source's, whatever the default is now.
    assert_eq!(last.config, None);
}

impl Fixture {
    fn approve_automatic_copy(&self, target: &Value) {
        self.db()
            .execute(
                "INSERT INTO project_claude_copy_accounts (project_id, account_id) VALUES (?1, ?2)",
                params![self.project, target.as_str().unwrap()],
            )
            .unwrap();
    }
}

/// A role in a project whose accounts change by themselves, before its limit.
fn switching() -> Option<(Fixture, Value)> {
    let (mut fixture, _) = moving(120_000)?;
    fixture.account();
    let (target, _) = fixture.mv_account("claude-second", "none");
    let first = fixture.start();
    fixture.verify(&first, "startup");
    fs::write(fixture.transcript(&first), "one\ntwo\n").unwrap();
    fixture.approve_automatic_copy(&target);
    ok(fixture.read(
        "account.project.set",
        json!({
            "project_id":fixture.project,"auto_move":true,"allowed":[{"account_id":target,"spend_cap":null}],
        }),
    ));
    Some((fixture, first))
}

#[test]
fn no_automatic_move_takes_a_begun_line_along() {
    let Some((mut fixture, first)) = switching() else {
        return;
    };
    let (tab, session) = (first["terminal"]["id"].clone(), Fixture::mv_session(&first));
    let mut person = Typist::attach(&fixture, &tab);
    ok(person.type_text(&fixture, 1, "And the "));
    let prompt = "<task-notification>\n<status>completed</status>\n</task-notification>";
    let notice = json!({"session_id":session,"prompt":prompt});
    fixture.mv_report(&tab, 1, Some("UserPromptSubmit"), notice);
    // Claude's idle report counts five seconds after the last input.
    std::thread::sleep(Duration::from_millis(5_100));
    fixture.mv_at_limit(&first);
    // The tab is looked at several times a second.
    std::thread::sleep(Duration::from_millis(1_500));
    for table in ["account_moves", "account_move_blocks"] {
        let count = fixture.mv_count(&format!("SELECT COUNT(*) FROM {table}"), []);
        assert_eq!(count, 0, "{table}");
    }
    let standing = fixture.mv_tab(&tab);
    assert_eq!(standing["generation"], 1);
    assert_eq!(standing["state"], "running");
    assert_eq!(standing["unsent_line"], true);

    // The line alone held it: once that is sent, the same role moves at its next limit.
    ok(person.type_text(&fixture, 1, "tests\r"));
    let own = json!({"session_id":session,"prompt":"And the tests"});
    fixture.mv_report(&tab, 1, Some("UserPromptSubmit"), own);
    poll("the line's turn", || {
        (fixture.mv_tab(&tab)["agent"]["state"] == "running").then_some(())
    });
    std::thread::sleep(Duration::from_millis(5_100));
    fixture.mv_at_limit(&first);
    poll("the automatic move", || {
        fixture.mv_row(
            "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
            [],
        )
    });
}

#[test]
fn an_answered_request_does_not_hold_the_automatic_move() {
    let Some((mut fixture, first)) = switching() else {
        return;
    };
    let (tab, session) = (first["terminal"]["id"].clone(), Fixture::mv_session(&first));
    let request = json!({"session_id":session,"tool_name":"Bash","tool_input":{"command":"ls"}});
    fixture.mv_report(&tab, 1, Some("PermissionRequest"), request);
    poll("the request", || {
        (fixture.mv_tab(&tab)["agent"]["state"] == "waiting_approval").then_some(())
    });
    let mut person = Typist::attach(&fixture, &tab);
    ok(person.type_text(&fixture, 1, "1"));
    std::thread::sleep(Duration::from_millis(5_100));
    fixture.mv_at_limit(&first);
    poll("the automatic move", || {
        fixture.mv_row(
            "SELECT move_id FROM account_moves WHERE trigger = 'limit_prompt'",
            [],
        )
    });
}

#[test]
fn a_move_by_hand_names_the_begun_line_it_lost() {
    let Some(mut setup) = at_limit() else { return };
    let (tab, generation) = (setup.tab(), setup.generation());
    let mut person = Typist::attach(&setup.fixture, &tab);
    ok(person.type_text(&setup.fixture, generation, "And the "));
    std::thread::sleep(Duration::from_millis(5_100));
    let first = setup.first.clone();
    setup.fixture.mv_idle(&first);
    let started = setup.start_move();
    setup.fixture.mv_wait(&started["move_id"], "verifying");
    let carried = setup.carried();
    setup.resume_confirmed(generation + 1, &carried);
    let done = setup.fixture.mv_wait(&started["move_id"], "done");
    assert_eq!(done["outcome"], "moved");
    assert_eq!(done["lost"], json!(["prompt_input"]));
}

impl Setup {
    /// What the form is told of the target's billing before the press.
    fn shown_as_verified(&mut self) -> bool {
        let args = json!({
            "terminal_id":self.tab(),"expect_generation":self.generation(),
            "to_account_id":self.target,
        });
        let preview = ok(self.fixture.read("account.move.preview", args));
        preview["billing_route_verified"].as_bool().unwrap()
    }

    /// `account.move` with what the form relies on; `None` is a client that does not say.
    fn move_relying(&mut self, verified: Option<bool>) -> Value {
        let mut args = json!({
            "terminal_id":self.tab(),"expect_generation":self.generation(),
            "to_account_id":self.target,
        });
        if let Some(verified) = verified {
            args["expect_billing_route_verified"] = json!(verified);
        }
        self.fixture.write("account.move", args)
    }

    /// The target's settings name a key of their own, so its subscription may not pay.
    fn target_with_own_key(&self, own_key: bool) {
        let settings = if own_key {
            r#"{"apiKeyHelper":"fixture-helper"}"#
        } else {
            "{}"
        };
        fs::write(self.target_home.join("settings.json"), settings).unwrap();
    }

    /// The move ends on the target, which is the only account launched after the source.
    fn arrives(&mut self, started: &Value) {
        let (generation, tab) = (self.generation(), self.tab());
        self.fixture.mv_wait_generation(&tab, generation + 1);
        let carried = self.carried();
        self.resume_confirmed(generation + 1, &carried);
        let done = self.fixture.mv_wait(&started["move_id"], "done");
        assert_eq!(done["outcome"], "moved", "{done}");
        poll("the second launch", || {
            (self.claude.launches() >= 2).then_some(())
        });
        let launches = self.claude.launches.lock().unwrap();
        assert_eq!(launches.len(), 2);
        assert_eq!(
            launches[1].config.as_deref(),
            Some(self.target_home.as_path())
        );
    }
}

/// Event: the target's settings get a key of their own while the form stands open.
#[test]
fn a_move_shown_as_paid_by_the_subscription_is_refused_once_it_is_not() {
    let Some(mut setup) = at_limit() else { return };
    assert!(setup.shown_as_verified());
    setup.target_with_own_key(true);
    let details = failed(setup.move_relying(Some(true)), "conflict", false);
    assert_eq!(details["reason"], "billing_changed", "{details}");
    assert_eq!(details["account_id"], setup.target);
    assert_eq!(details["billing_route_verified"], false);
    // Nothing was stopped, recorded or started.
    let tab = setup.tab();
    let listed = setup.fixture.mv_tab(&tab);
    assert_eq!(listed["state"], "running");
    assert_eq!(listed["generation"], setup.generation());
    assert_eq!(listed["accounts"][0]["account_id"], setup.source);
    let moves = "SELECT COUNT(*) FROM account_moves";
    assert_eq!(setup.fixture.mv_count(moves, []), 0);
    assert_eq!(setup.claude.launches(), 1);
    // The form shows the warning now, and a press under it relies on nothing.
    assert!(!setup.shown_as_verified());
    let started = ok(setup.move_relying(None))["move"].clone();
    setup.arrives(&started);
}

/// Event: the same settings change after the source has ended.
#[test]
fn a_move_shown_as_paid_by_the_subscription_goes_back_when_that_ends_before_the_launch() {
    let Some(mut setup) = at_limit() else { return };
    assert!(setup.shown_as_verified());
    let started = ok(setup.move_relying(Some(true)))["move"].clone();
    let default_home = setup.fixture.account_home.clone();
    let hold = setup.claude.hold(&default_home, Held::Version);
    poll("the launch planning", || hold.reached().then_some(()));
    setup.target_with_own_key(true);
    hold.release();
    setup.rolled_back_without_the_target(&started, "conflict");
    let details = setup.fixture.mv_get(&started["move_id"])["failure"]["details"].clone();
    assert_eq!(details["reason"], "billing_changed", "{details}");
    assert_eq!(details["account_id"], setup.target);
    let tab = setup.tab();
    let listed = setup.fixture.mv_tab(&tab);
    assert_eq!(listed["state"], "running");
    assert_eq!(listed["accounts"][0]["account_id"], setup.source);
}

#[test]
fn a_move_goes_on_when_its_billing_is_no_worse_than_shown_or_nothing_was_relied_on() {
    for (shown, now, relied) in [
        // Confirmed, and still so.
        (true, true, Some(true)),
        // Under the warning, in both forms the contract allows.
        (false, false, None),
        (false, false, Some(false)),
        // Under the warning, and it got better.
        (false, true, None),
        // A client that does not say what it showed, as before the field.
        (true, false, None),
    ] {
        let Some(mut setup) = at_limit() else { return };
        setup.target_with_own_key(!shown);
        assert_eq!(setup.shown_as_verified(), shown);
        setup.target_with_own_key(!now);
        let started = ok(setup.move_relying(relied))["move"].clone();
        setup.arrives(&started);
    }
}
