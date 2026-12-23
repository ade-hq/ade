//! Subscription ceilings and project shares enforced on role tabs
//! (accounts.md 4.4): refused starts, stops at the end of a turn once the tab
//! is quiet, the periodic check, the owner's notification, window resets,
//! unknown readings and raised limits, on Claude Code roles and on Codex roles
//! with a fake app-server.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use ade_platform::{
    IpcStream, Stage, TraceEvent, TraceSink,
    fake::{Event, ProcCtx},
};
use base64::{Engine, engine::general_purpose::STANDARD};

use super::*;

/// The gate decisions and stop notifications the core traced, in order.
#[derive(Default)]
struct Gates(Mutex<Vec<(&'static str, Value)>>);

impl TraceSink for Gates {
    fn event(&self, event: &TraceEvent) {
        let Stage::Core(stage) = &event.stage else {
            return;
        };
        let stage: &'static str = stage;
        if stage.starts_with("account.gate_") || stage == "notifications.gate_stop" {
            let tag = serde_json::from_str(&event.tag).unwrap_or_else(|_| json!(event.tag));
            self.0.lock().unwrap().push((stage, tag));
        }
    }
}

impl Gates {
    /// Wait for the `nth` (from 1) trace of `stage` about `terminal`.
    fn wait(&self, stage: &str, terminal: &Value, nth: usize) -> Value {
        let bound = Instant::now() + BOUND;
        loop {
            let seen: Vec<Value> = self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, tag)| {
                    *name == stage && (tag["terminal_id"] == *terminal || *tag == *terminal)
                })
                .map(|(_, tag)| tag.clone())
                .collect();
            if seen.len() >= nth {
                return seen[nth - 1].clone();
            }
            assert!(
                Instant::now() < bound,
                "no {stage} #{nth} for {terminal}: {:?}",
                self.0.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn count(&self, stage: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| *name == stage)
            .count()
    }
}

fn gated() -> (Fixture, Arc<Gates>) {
    gated_every(None)
}

/// A gated fixture whose core reads limits at most every `interval_ms`, the
/// period of its gate checks too; `None` keeps the default minute.
fn gated_every(interval_ms: Option<i64>) -> (Fixture, Arc<Gates>) {
    let gates = Arc::new(Gates::default());
    let sink = gates.clone();
    let fixture = Fixture::with_config(FakeContainment::Cgroup, None, move |config| {
        config.trace_sinks.push(sink);
        if let Some(interval) = interval_ms {
            // The fake platform keeps the core's configuration under ade/config.
            let dir = config.root.join("ade/config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("config.toml"),
                format!("reading_min_interval_ms = {interval}\n"),
            )
            .unwrap();
        }
    });
    (fixture, gates)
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

impl Fixture {
    fn report(&mut self, result: &Value, source: &str, event: Option<&str>, payload: Value) {
        let terminal = &result["terminal"];
        // `event` is required: the hook event, null for a status line.
        let args = json!({
            "terminal_id":terminal["id"],"generation":terminal["generation"],"source":source,
            "event":event,"payload_bytes":payload.to_string().len(),"payload":payload,
            "truncated":false,
        });
        self.core.write(
            &mut *self.connection,
            &json!({"t":"ntf","op":"adapter.report","args":args}),
        );
    }

    /// A status line after a new API response, with documented-shape quota rows.
    fn statusline(&mut self, result: &Value, prompt: &str, rate_limits: Value) {
        let recorded: Value = serde_json::from_str(include_str!("recorded.json")).unwrap();
        let mut payload = recorded["statusline"].clone();
        payload["session_id"] = result["terminal"]["agent"]["session"]["id"].clone();
        payload["prompt_id"] = json!(prompt);
        payload["rate_limits"] = rate_limits;
        self.report(result, "claude_statusline", None, payload);
    }

    /// Claude Code's `idle_prompt`: confirmed idle, the end of the turn.
    fn idle(&mut self, result: &Value) {
        let payload = json!({
            "hook_event_name":"Notification","notification_type":"idle_prompt",
            "session_id":result["terminal"]["agent"]["session"]["id"],
        });
        self.report(result, "claude_hook", Some("Notification"), payload);
    }

    fn ceiling(&mut self, account: &Value, percent: Value) {
        ok(self.read(
            "account.update",
            json!({"account_id":account,"limit_ceiling_percent":percent}),
        ));
    }

    fn share(&mut self, project: &str, percent: Value) {
        ok(self.read(
            "account.project.set",
            json!({"project_id":project,"auto_move":false,"allowed":[],"limit_share_percent":percent}),
        ));
    }

    fn tab_state(&mut self, result: &Value) -> Value {
        let id = &result["terminal"]["id"];
        let project = result["terminal"]["project_id"].clone();
        ok(self.read("terminal.list", json!({"project_id":project})))["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == *id)
            .unwrap()["state"]
            .clone()
    }

    /// Store a reading as the readers would, with one five-hour window.
    fn reading(&self, account: &Value, used: u32, resets_at: i64) {
        let reading = json!({
            "source":"claude_statusline","read_at":rfc3339(unix_seconds()),"verdict":"full",
            "windows":[{"name":"five_hour","used_percent":used,"resets_at":rfc3339(resets_at),
                        "window_minutes":null,"reached":false}],
        });
        self.db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, 1)
                 ON CONFLICT (account_id) DO UPDATE SET reading = excluded.reading",
                params![account.as_str().unwrap(), reading.to_string()],
            )
            .unwrap();
    }

    /// A second single-agent project beside the fixture's own, its paths in
    /// the same canonical form as the platform gave the first.
    fn second_project(&self) -> String {
        let db = self.db();
        let (path, git): (String, String) = db
            .query_row(
                "SELECT canonical_path, common_dir FROM projects WHERE id = ?1",
                [&self.project],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let second = format!("{}second", path.strip_suffix("fixture").unwrap());
        let second_git = git.replacen(&path, &second, 1);
        fs::create_dir_all(&second_git).unwrap();
        let id = Uuid::now_v7().to_string();
        // Role starts never compare file ids; the worktree registry does, through
        // git, and this fixture has no repository for it to read.
        db.execute("INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
            VALUES (?1,'second','Second',?2,?2,'fixture-second',?3,'fixture-second-git','ok',1,1)",
            params![id, second, second_git]).unwrap();
        id
    }

    /// `verify` for a role of another project: the fixture lists its own
    /// project's tabs.
    fn verify_in(&mut self, project: &str, result: &Value) {
        let own = std::mem::replace(&mut self.project, project.to_owned());
        self.verify(result, "startup");
        self.project = own;
    }

    fn start_in(&mut self, project: &str) -> Value {
        ok(self.write(
            "agent.start",
            json!({"project_id":project,"role":{"key":"agent","title":"Fixture role"},"client":"claude_code"}),
        ))
    }

    /// Weighted usage of a role in the current hour: input tokens weigh 20.
    fn usage(&self, result: &Value, account: &Value, input_tokens: i64) {
        let hour = unix_seconds() / 3600 * 3_600_000;
        let terminal = &result["terminal"];
        self.db().execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id, role_id,
               client, account_id, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
             VALUES (?1, ?2, ?3, 'fixture-model', ?4, ?5, ?6, 'claude_code', ?7, ?8, 0, 0, 0, 'transcript')",
            params![
                terminal["id"].as_str().unwrap(),
                terminal["generation"].as_i64().unwrap(),
                terminal["agent"]["session"]["id"].as_str().unwrap(),
                hour,
                terminal["project_id"].as_str().unwrap(),
                result["role"]["id"].as_str().unwrap(),
                account.as_str().unwrap(),
                input_tokens,
            ],
        ).unwrap();
    }
}

#[test]
fn a_reading_over_the_ceiling_stops_the_role_at_its_turn_end_and_refuses_starts() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);

    let reset = unix_seconds() + 3_600;
    fixture.statusline(
        &first,
        "over-ceiling",
        json!({"five_hour":{"used_percentage":95,"resets_at":reset}}),
    );
    let pending = gates.wait("account.gate_pending", &terminal, 1);
    assert_eq!(pending["reason"], "ceiling_reached");
    assert_eq!(pending["account_id"], account);
    assert_eq!(fixture.tab_state(&first), "running", "stopped mid-turn");

    fixture.idle(&first);
    gates.wait("account.gate_stop", &terminal, 1);
    gates.wait("notifications.gate_stop", &terminal, 1);
    let bound = Instant::now() + BOUND;
    while fixture.tab_state(&first) != "exited" {
        assert!(Instant::now() < bound, "the role did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }

    let listed = ok(fixture.read("account.list", json!({})));
    let ceiling = &listed["accounts"][0]["ceiling"];
    assert_eq!(ceiling["state"], "at", "{listed}");
    assert_eq!(ceiling["window"], "five_hour");
    assert_eq!(ceiling["resets_at"], rfc3339(reset));

    let refused = fixture.relaunch(&first, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(details["reason"], "ceiling_reached");
    assert_eq!(details["limit_percent"], 90);
    assert_eq!(details["window"], "five_hour");
    assert_eq!(details["resets_at"], rfc3339(reset));
    let resolved = fixture.read(
        "account.resolve",
        json!({"client":"claude_code","project_id":fixture.project}),
    );
    assert_eq!(
        failed(resolved, "account_unusable", false)["reason"],
        "ceiling_reached"
    );
}

#[test]
fn the_window_reset_lifts_the_ceiling() {
    let (mut fixture, _) = gated();
    let account = fixture.account();
    fixture.ceiling(&account, json!(90));
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    let refused = fixture.write("agent.start", fixture.start_args());
    assert_eq!(
        failed(refused, "account_unusable", false)["reason"],
        "ceiling_reached"
    );
    // The vendor's reset time passed: the window restarts at 0%.
    fixture.reading(&account, 95, unix_seconds() - 1);
    let started = fixture.start();
    assert_eq!(
        started["terminal"]["agent"]["role_id"],
        started["role"]["id"]
    );
}

#[test]
fn an_unknown_reading_refuses_new_starts_but_never_stops_a_running_role() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    // No reading yet, and the fixture's sign-in qualifies for no idle probe.
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);
    fixture.idle(&first);
    let unknown = gates.wait("account.gate_unknown", &terminal, 2);
    assert_eq!(unknown["reason"], "ceiling_unknown");
    assert_eq!(gates.count("account.gate_stop"), 0);
    assert_eq!(fixture.tab_state(&first), "running");

    let refused = fixture.relaunch(&first, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(details["reason"], "ceiling_unknown");
    assert_eq!(details["limit_percent"], 90);
    assert_eq!(fixture.tab_state(&first), "running");
    let listed = ok(fixture.read("account.list", json!({})));
    assert_eq!(listed["accounts"][0]["ceiling"]["state"], "unknown");
}

#[test]
fn an_unknown_share_refuses_new_starts_but_never_stops_a_running_role() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    let project = fixture.project.clone();
    // No ceiling and no reading yet: the share cannot be told.
    fixture.share(&project, json!(50));
    let unknown = gates.wait("account.gate_unknown", &terminal, 1);
    assert_eq!(unknown["reason"], "share_unknown");
    assert_eq!(fixture.tab_state(&first), "running");

    let refused = fixture.relaunch(&first, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(
        (
            &details["reason"],
            &details["limit_percent"],
            &details["account_id"]
        ),
        (&json!("share_unknown"), &json!(50), &account)
    );
    assert_eq!(fixture.tab_state(&first), "running");
    assert_eq!(gates.count("account.gate_stop"), 0);
}

#[test]
fn raising_the_ceiling_cancels_the_pending_stop_and_admits_starts() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);
    let reset = unix_seconds() + 3_600;
    fixture.statusline(
        &first,
        "over-ceiling",
        json!({"five_hour":{"used_percentage":95,"resets_at":reset}}),
    );
    gates.wait("account.gate_pending", &terminal, 1);

    fixture.ceiling(&account, json!(99));
    gates.wait("account.gate_clear", &terminal, 1);
    fixture.idle(&first);
    gates.wait("account.gate_clear", &terminal, 2);
    assert_eq!(gates.count("account.gate_stop"), 0);
    assert_eq!(fixture.tab_state(&first), "running");
    let resolved = ok(fixture.read(
        "account.resolve",
        json!({"client":"claude_code","project_id":fixture.project}),
    ));
    assert_eq!(resolved["account"]["ceiling"]["state"], "under");
    assert_eq!(resolved["account"]["ceiling"]["percent"], 95);
}

#[test]
fn project_a_stops_at_its_share_while_project_b_on_all_limits_keeps_running() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let a_project = fixture.project.clone();
    let b_project = fixture.second_project();
    let a = fixture.start_in(&a_project);
    fixture.verify(&a, "startup");
    let b = fixture.start_in(&b_project);
    fixture.verify_in(&b_project, &b);
    let (a_terminal, b_terminal) = (a["terminal"]["id"].clone(), b["terminal"]["id"].clone());
    // The ceiling stays under; it makes B's checks visible as clear.
    fixture.ceiling(&account, json!(95));
    gates.wait("account.gate_unknown", &a_terminal, 1);
    gates.wait("account.gate_unknown", &b_terminal, 1);
    fixture.share(&a_project, json!(5));
    gates.wait("account.gate_unknown", &a_terminal, 2);
    fixture.share(&b_project, Value::Null);
    gates.wait("account.gate_unknown", &b_terminal, 2);
    // A 100 and B 900 weighted input tokens: at 80% used, A holds 8% and B 72%.
    fixture.usage(&a, &account, 5);
    fixture.usage(&b, &account, 45);

    fixture.statusline(
        &b,
        "shared-account",
        json!({"five_hour":{"used_percentage":80,"resets_at":unix_seconds() + 3_600}}),
    );
    let pending = gates.wait("account.gate_pending", &a_terminal, 1);
    assert_eq!(pending["reason"], "share_reached");
    gates.wait("account.gate_clear", &b_terminal, 1);

    fixture.idle(&a);
    fixture.idle(&b);
    gates.wait("account.gate_stop", &a_terminal, 1);
    gates.wait("notifications.gate_stop", &a_terminal, 1);
    gates.wait("account.gate_clear", &b_terminal, 2);
    let bound = Instant::now() + BOUND;
    while fixture.tab_state(&a) != "exited" {
        assert!(Instant::now() < bound, "project A did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fixture.tab_state(&b), "running");
    assert_eq!(gates.count("account.gate_stop"), 1);

    let shares = |fixture: &mut Fixture, project: &str| {
        ok(fixture.read("account.project.get", json!({"project_id":project})))["shares"][0].clone()
    };
    let a_share = shares(&mut fixture, &a_project);
    assert_eq!(
        (
            &a_share["account_id"],
            &a_share["state"],
            &a_share["percent"]
        ),
        (&account, &json!("at"), &json!(8))
    );
    let b_share = shares(&mut fixture, &b_project);
    assert_eq!(
        (&b_share["state"], &b_share["percent"]),
        (&json!("none"), &json!(72))
    );
    let refused = fixture.relaunch(&a, "new", json!({}));
    let details = failed(refused, "account_unusable", false);
    assert_eq!(details["reason"], "share_reached");
    assert_eq!(
        (&details["limit_percent"], &details["percent"]),
        (&json!(5), &json!(8))
    );
}

/// The start of the current UTC bucket hour, in ms.
fn current_hour() -> i64 {
    unix_seconds() / 3_600 * 3_600_000
}

impl Fixture {
    /// Weighted usage of a project on the account in one bucket hour, without
    /// a role: input tokens weigh 20.
    fn usage_at(&self, account: &Value, project: &str, hour: i64, input_tokens: i64) {
        self.db().execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id, role_id,
               client, account_id, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
             VALUES (?1, 1, '', 'fixture-model', ?2, ?3, 'fixture-role', 'claude_code', ?4, ?5, 0, 0, 0, 'transcript')",
            params![Uuid::now_v7().to_string(), hour, project, account.as_str().unwrap(), input_tokens],
        ).unwrap();
    }

    fn project_share(&mut self, project: &str) -> Value {
        ok(self.read("account.project.get", json!({"project_id":project})))["shares"][0].clone()
    }

    fn wait_exited(&mut self, result: &Value) {
        let bound = Instant::now() + BOUND;
        while self.tab_state(result) != "exited" {
            assert!(Instant::now() < bound, "the role did not stop");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn tab(&mut self, result: &Value) -> Value {
        let id = result["terminal"]["id"].clone();
        self.listed()
            .into_iter()
            .find(|tab| tab["id"] == id)
            .unwrap()
    }

    /// A connection of its own, greeted as the window greets the core.
    fn second_connection(&self) -> Box<dyn IpcStream> {
        let mut connection = self.core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "accounts"]);
        self.core.write(&mut *connection, &greeting);
        assert_eq!(self.core.read(&mut *connection)["t"], "welcome");
        connection
    }

    /// Codex's `agent-turn-complete` notification for the role's generation.
    fn codex_turn_end(&mut self, result: &Value) {
        let payload = json!({
            "type":"agent-turn-complete","thread-id":"00000000-0000-7000-8000-000000000016",
            "turn-id":Uuid::now_v7(),"cwd":result["terminal"]["cwd"],"client":"codex-tui",
            "input-messages":["Fixture turn"],"last-assistant-message":"Fixture response",
        });
        self.report(result, "codex_notify", None, payload);
    }

    /// Let the stored reading age past the reading interval.
    fn age_reading(&self, account: &Value) {
        let db = self.db();
        let id = account.as_str().unwrap();
        let stored: String = db
            .query_row(
                "SELECT reading FROM account_readings WHERE account_id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        let mut reading: Value = serde_json::from_str(&stored).unwrap();
        reading["read_at"] = json!(rfc3339(unix_seconds() - 120));
        db.execute(
            "UPDATE account_readings SET reading = ?2 WHERE account_id = ?1",
            params![id, reading.to_string()],
        )
        .unwrap();
    }
}

/// A control attachment that types into a role tab, on its own connection.
/// The fake Codex role writes no output until its server prints, so no
/// output frame reaches it after the empty snapshot while it types.
struct Typist {
    connection: Box<dyn IpcStream>,
    stream: Value,
    generation: Value,
}

impl Typist {
    fn attach(fixture: &Fixture, result: &Value) -> Self {
        let mut connection = fixture.second_connection();
        let attached = ok(fixture.core.request(
            &mut *connection,
            30,
            "terminal.attach",
            json!({"terminal_id":result["terminal"]["id"],"mode":"control"}),
        ));
        // The snapshot event follows the response; an empty screen sends no
        // chunks after it.
        let snapshot = fixture.core.read(&mut *connection);
        assert_eq!(snapshot["name"], "stream.snapshot", "{snapshot}");
        assert_eq!(snapshot["data"]["bytes"], 0, "{snapshot}");
        Self {
            connection,
            stream: attached["stream"].clone(),
            generation: result["terminal"]["generation"].clone(),
        }
    }

    /// Type `text`; the reply comes once the tab took the bytes.
    fn type_text(&mut self, fixture: &Fixture, text: &str) {
        ok(fixture.core.request(
            &mut *self.connection,
            31,
            "terminal.input",
            json!({"stream":self.stream,"expect_generation":self.generation,"data":STANDARD.encode(text)}),
        ));
    }
}

/// What the fake Codex app-server answers: the signed-in identity, `None`
/// when the home is signed out, and the used percent of its five-hour window,
/// and how many limit reads it served. While `printing` holds, the fake role
/// draws a dot every 100 ms, as a running turn draws its progress.
struct CodexServer {
    identity: Mutex<Option<String>>,
    used: Mutex<u32>,
    reads: AtomicUsize,
    printing: AtomicBool,
}

impl CodexServer {
    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn serve(&self, ctx: &ProcCtx) {
        let mut buffer = Vec::new();
        if app_server_line(ctx, &mut buffer).is_none() {
            return;
        }
        let _ = ctx.write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n");
        let (Some(_), Some(request)) = (
            app_server_line(ctx, &mut buffer),
            app_server_line(ctx, &mut buffer),
        ) else {
            return;
        };
        let result = match request["method"].as_str() {
            Some("account/read") => json!({
                "requiresOpenaiAuth":true,
                "account":self.identity.lock().unwrap().as_ref().map(|email| json!({
                    "type":"chatgpt","email":email,"planType":"plus",
                })),
            }),
            Some("account/rateLimits/read") => {
                self.reads.fetch_add(1, Ordering::SeqCst);
                json!({"rateLimits":{"limitId":"codex","primary":{
                    "usedPercent":*self.used.lock().unwrap(),"windowDurationMins":300,
                    "resetsAt":unix_seconds() + 3_600,
                }}})
            }
            _ => return,
        };
        let _ = ctx.write_out(format!("{}\n", json!({"id":1,"result":result})).as_bytes());
    }
}

fn app_server_line(ctx: &ProcCtx, buffer: &mut Vec<u8>) -> Option<Value> {
    loop {
        if let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            return serde_json::from_slice(&line).ok();
        }
        match ctx.next_event(true, BOUND) {
            Ok(Event::Input(bytes)) => buffer.extend(bytes),
            _ => return None,
        }
    }
}

/// A Codex subscription served by the fake app-server, `used` percent spent.
fn codex_account(used: u32) -> (Fixture, Arc<Gates>, Arc<CodexServer>, Value) {
    codex_account_every(used, None)
}

fn codex_account_every(
    used: u32,
    interval_ms: Option<i64>,
) -> (Fixture, Arc<Gates>, Arc<CodexServer>, Value) {
    let (mut fixture, gates) = gated_every(interval_ms);
    let home = fixture.account_home.with_file_name("codex-gates");
    fs::create_dir(&home).unwrap();
    let server = Arc::new(CodexServer {
        identity: Mutex::new(Some("fixture-one".into())),
        used: Mutex::new(used),
        reads: AtomicUsize::new(0),
        printing: AtomicBool::new(false),
    });
    let program = fixture.bin.join("codex");
    fs::create_dir_all(&fixture.bin).unwrap();
    fs::write(&program, "").unwrap();
    let served = server.clone();
    fixture.machine.register_program(
        &program,
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.175.0\n").unwrap();
            } else if args == ["app-server"] {
                served.serve(&ctx);
            } else {
                let end = Instant::now() + Duration::from_secs(60);
                while Instant::now() < end {
                    if served.printing.load(Ordering::SeqCst) && ctx.write_out(b".").is_err() {
                        return;
                    }
                    if !matches!(ctx.sleep(Duration::from_millis(100)), Ok(None)) {
                        return;
                    }
                }
            }
        }),
    );
    let account = ok(fixture.write(
        "account.register",
        json!({"client":"codex","path":home,"kind":"subscription","label":"Codex fixture"}),
    ))["account"]["id"]
        .clone();
    (fixture, gates, server, account)
}

/// A Codex role started with a prompt on a Codex subscription.
fn codex_role(used: u32) -> (Fixture, Arc<Gates>, Arc<CodexServer>, Value, Value) {
    codex_role_every(used, None)
}

fn codex_role_every(
    used: u32,
    interval_ms: Option<i64>,
) -> (Fixture, Arc<Gates>, Arc<CodexServer>, Value, Value) {
    let (mut fixture, gates, server, account) = codex_account_every(used, interval_ms);
    let mut args = fixture.start_args();
    args["client"] = json!("codex");
    args["account_id"] = account.clone();
    args["model"] = json!("gpt-5.2");
    args["prompt"] = json!("Fixture first turn");
    let started = ok(fixture.write("agent.start", args));
    (fixture, gates, server, account, started)
}

#[test]
fn the_boundary_hour_counts_whole_for_the_checked_project_only() {
    let (mut fixture, _) = gated();
    let account = fixture.account();
    let a_project = fixture.project.clone();
    let b_project = fixture.second_project();
    // The window starts at 45 past the boundary hour, two hours back.
    let boundary = current_hour() - 2 * 3_600_000;
    let reset = (boundary + 45 * 60_000) / 1_000 + 5 * 3_600;
    fixture.reading(&account, 80, reset);
    fixture.share(&a_project, json!(50));
    fixture.share(&b_project, json!(50));
    // In the boundary hour A used 200 weighted tokens after the start and B
    // 1800 before it; the buckets cannot tell which side of the start.
    fixture.usage_at(&account, &a_project, boundary, 10);
    fixture.usage_at(&account, &b_project, boundary, 90);
    // A's true share is the whole 80%, B's none of it: each project counts
    // its own boundary hour and not the other's, so neither stops late.
    for project in [&a_project, &b_project] {
        let share = fixture.project_share(project);
        assert_eq!(
            (&share["state"], &share["percent"]),
            (&json!("at"), &json!(80)),
            "{project}"
        );
    }
    // Use after the boundary hour counts for every project: A 200 of 800.
    fixture.usage_at(&account, &b_project, current_hour(), 30);
    let a = fixture.project_share(&a_project);
    assert_eq!((&a["state"], &a["percent"]), (&json!("under"), &json!(20)));
    let b = fixture.project_share(&b_project);
    assert_eq!((&b["state"], &b["percent"]), (&json!("at"), &json!(80)));
}

#[test]
fn usage_committed_after_the_idle_check_stops_the_role_at_its_share() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    let project = fixture.project.clone();
    fixture.reading(&account, 80, unix_seconds() + 3_600);
    // Another project used 900 weighted tokens this hour; this one none yet.
    fixture.usage_at(&account, "fixture-other", current_hour(), 45);
    fixture.share(&project, json!(50));
    gates.wait("account.gate_clear", &terminal, 1);
    fixture.idle(&first);
    gates.wait("account.gate_clear", &terminal, 2);

    // The turn's usage lands after the idle check: 2583 of 3483 weighted
    // tokens, 59% of the 80% used.
    let mut record = crate::usage::row("late-usage", 100);
    record["timestamp"] = json!(rfc3339(unix_seconds()));
    crate::usage::append(&fixture.transcript(&first), record);
    let stop = gates.wait("account.gate_stop", &terminal, 1);
    assert_eq!(stop["reason"], "share_reached");
    fixture.wait_exited(&first);
}

#[test]
fn a_ceiling_reached_while_a_relaunch_waits_refuses_its_spawn() {
    let (mut fixture, _) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    // No ceiling yet: the relaunch passes its gates and waits for idle.
    let op_id = Uuid::now_v7();
    let mut args = target(&first);
    args["session"] = json!("new");
    args["wait_ms"] = json!(4_000);
    fixture.core.write(
        &mut *fixture.connection,
        &json!({"t":"req","id":11,"op":"agent.relaunch","op_id":op_id,"args":args}),
    );
    let mut owner = fixture.second_connection();
    let bound = Instant::now() + BOUND;
    while fixture
        .core
        .request(&mut *owner, 20, "operation.get", json!({"op_id":op_id}))["ok"]
        != true
    {
        assert!(Instant::now() < bound, "the relaunch was not admitted");
        std::thread::sleep(Duration::from_millis(10));
    }
    ok(fixture.core.request(
        &mut *owner,
        21,
        "account.update",
        json!({"account_id":account,"limit_ceiling_percent":90}),
    ));
    let payload = json!({
        "hook_event_name":"Notification","notification_type":"idle_prompt",
        "session_id":first["terminal"]["agent"]["session"]["id"],
    });
    fixture.core.write(
        &mut *owner,
        &json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":first["terminal"]["id"],"generation":first["terminal"]["generation"],
            "source":"claude_hook","event":"Notification","payload":payload,
            "payload_bytes":payload.to_string().len(),"truncated":false,
        }}),
    );
    let reply = fixture.core.read(&mut *fixture.connection);
    assert_eq!(reply["id"], 11, "{reply}");
    assert_eq!(reply["error"]["code"], "account_unusable", "{reply}");
    assert_eq!(reply["error"]["details"]["reason"], "ceiling_reached");
    assert_eq!(reply["error"]["details"]["limit_percent"], 90);
}

#[test]
fn another_identity_in_the_codex_home_drops_the_stored_reading() {
    let (mut fixture, _, server, account) = codex_account(95);
    let args = json!({"account_id":account});
    let checked = ok(fixture.read("account.check_sign_in", args.clone()));
    assert_eq!(checked["account"]["sign_in"]["identity"], "fixture-one");
    fixture.ceiling(&account, json!(90));
    let read = ok(fixture.read("account.read_limits", args.clone()));
    assert_eq!(read["reading"]["windows"][0]["used_percent"], 95);
    let listed = ok(fixture.read("account.list", json!({})));
    assert_eq!(listed["accounts"][0]["ceiling"]["state"], "at", "{listed}");

    // Another identity signs in to the same home: 95% was the first one's.
    *server.identity.lock().unwrap() = Some("fixture-two".into());
    std::thread::sleep(Duration::from_millis(5));
    let switched = ok(fixture.read("account.check_sign_in", args));
    assert_eq!(switched["account"]["sign_in"]["identity"], "fixture-two");
    assert!(switched["account"]["limits"].is_null(), "{switched}");
    assert_eq!(switched["account"]["ceiling"]["state"], "unknown");
}

#[test]
fn each_codex_turn_end_reads_the_limits_within_the_reading_interval() {
    let (mut fixture, gates, server, account, started) = codex_role(89);
    let terminal = started["terminal"]["id"].clone();
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);
    assert_eq!(server.reads(), 0);
    fixture.codex_turn_end(&started);
    gates.wait("account.gate_clear", &terminal, 1);
    assert_eq!(server.reads(), 1);
    // Inside the reading interval the turn end keeps the stored reading.
    fixture.codex_turn_end(&started);
    gates.wait("account.gate_clear", &terminal, 2);
    assert_eq!(server.reads(), 1);

    *server.used.lock().unwrap() = 91;
    fixture.age_reading(&account);
    let mut typist = Typist::attach(&fixture, &started);
    typist.type_text(&fixture, "Fixture next turn\r");
    fixture.codex_turn_end(&started);
    let stop = gates.wait("account.gate_stop", &terminal, 1);
    assert_eq!(stop["reason"], "ceiling_reached");
    assert_eq!(server.reads(), 2);
    fixture.wait_exited(&started);
}

#[test]
fn a_codex_role_without_recorded_use_carries_the_whole_reading() {
    let (mut fixture, gates, _, account, started) = codex_role(80);
    let terminal = started["terminal"]["id"].clone();
    let project = fixture.project.clone();
    fixture.reading(&account, 80, unix_seconds() + 3_600);
    // ADE records no Codex usage: all 80% was used outside ADE, and the
    // project carries it against its 50% share.
    fixture.share(&project, json!(50));
    let pending = gates.wait("account.gate_pending", &terminal, 1);
    assert_eq!(pending["reason"], "share_reached");
    fixture.codex_turn_end(&started);
    gates.wait("account.gate_stop", &terminal, 1);
    fixture.wait_exited(&started);
    let stop = fixture.tab(&started)["agent"]["gate_stop"].clone();
    assert_eq!(
        (&stop["gate"], &stop["limit_percent"], &stop["percent"]),
        (&json!("project_share"), &json!(50), &json!(80)),
        "{stop}"
    );
    let share = fixture.project_share(&project);
    assert_eq!(
        (&share["state"], &share["percent"]),
        (&json!("at"), &json!(80))
    );
}

impl Gates {
    /// Wait until `terminal` has a `pending`th pending check or any stop, and
    /// tell whether it was stopped.
    fn pending_or_stop(&self, terminal: &Value, pending: usize) -> bool {
        let bound = Instant::now() + BOUND;
        loop {
            let seen = |stage: &str| {
                self.0
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(name, tag)| *name == stage && tag["terminal_id"] == *terminal)
                    .count()
            };
            if seen("account.gate_stop") > 0 {
                return true;
            }
            if seen("account.gate_pending") >= pending {
                return false;
            }
            assert!(
                Instant::now() < bound,
                "no pending #{pending} or stop for {terminal}: {:?}",
                self.0.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn a_role_left_idle_past_its_ceiling_stops_at_the_next_periodic_check() {
    let (mut fixture, gates, server, account, started) = codex_role_every(89, Some(1_500));
    let terminal = started["terminal"]["id"].clone();
    fixture.ceiling(&account, json!(90));
    fixture.codex_turn_end(&started);
    gates.wait("account.gate_clear", &terminal, 1);
    // The vendor moves past the ceiling and nothing else happens in the tab:
    // no input, no output, no report.
    *server.used.lock().unwrap() = 91;
    let stop = gates.wait("account.gate_stop", &terminal, 1);
    assert_eq!(stop["reason"], "ceiling_reached");
    assert_eq!(server.reads(), 2, "one read per reading interval");
    fixture.wait_exited(&started);
}

#[test]
fn signing_out_and_in_again_drops_the_stored_reading() {
    let (mut fixture, _, server, account) = codex_account(95);
    let args = json!({"account_id":account});
    let checked = ok(fixture.read("account.check_sign_in", args.clone()));
    assert_eq!(checked["account"]["sign_in"]["identity"], "fixture-one");
    fixture.ceiling(&account, json!(90));
    let read = ok(fixture.read("account.read_limits", args.clone()));
    assert_eq!(read["reading"]["windows"][0]["used_percent"], 95);

    // The home signs out: 95% was the signed-out identity's.
    *server.identity.lock().unwrap() = None;
    std::thread::sleep(Duration::from_millis(5));
    let signed_out = ok(fixture.read("account.check_sign_in", args.clone()));
    assert_eq!(signed_out["account"]["sign_in"]["state"], "signed_out");
    assert!(signed_out["account"]["limits"].is_null(), "{signed_out}");
    assert_eq!(signed_out["account"]["ceiling"]["state"], "unknown");

    // Another identity signs in to the home and gets a reading of its own.
    *server.identity.lock().unwrap() = Some("fixture-two".into());
    *server.used.lock().unwrap() = 40;
    std::thread::sleep(Duration::from_millis(5));
    let signed_in = ok(fixture.read("account.check_sign_in", args.clone()));
    assert_eq!(signed_in["account"]["sign_in"]["identity"], "fixture-two");
    assert!(signed_in["account"]["limits"].is_null(), "{signed_in}");
    let read = ok(fixture.read("account.read_limits", args));
    assert_eq!(read["reading"]["windows"][0]["used_percent"], 40);
    let listed = ok(fixture.read("account.list", json!({})));
    assert_eq!(
        listed["accounts"][0]["ceiling"]["state"], "under",
        "{listed}"
    );
}

#[test]
fn a_turn_that_ends_right_after_its_input_stops_only_once_the_tab_is_quiet() {
    let (mut fixture, gates, _, account, started) = codex_role(95);
    let terminal = started["terminal"]["id"].clone();
    // The launch prompt's turn ends before any gate applies.
    fixture.codex_turn_end(&started);
    let mut typist = Typist::attach(&fixture, &started);
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    let typed = Instant::now();
    typist.type_text(&fixture, "Fixture next turn\r");
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_pending", &terminal, 1);
    // The typed turn ends at once: input reached the tab inside the quiet
    // period, so the check holds the stop.
    fixture.codex_turn_end(&started);
    assert!(
        !gates.pending_or_stop(&terminal, 2),
        "stopped inside the quiet period"
    );
    assert_eq!(fixture.tab_state(&started), "running");
    // No further event: the clock checks again once the tab is quiet.
    let stop = gates.wait("account.gate_stop", &terminal, 1);
    assert_eq!(stop["reason"], "ceiling_reached");
    assert!(
        typed.elapsed() >= Duration::from_secs(2),
        "stopped {:?} after the input",
        typed.elapsed()
    );
    fixture.wait_exited(&started);
}

#[test]
fn a_completion_without_a_thread_leaves_a_reached_codex_gate_pending() {
    let (mut fixture, gates, _, account) = codex_account(95);
    let mut args = fixture.start_args();
    args["client"] = json!("codex");
    args["account_id"] = account.clone();
    args["model"] = json!("gpt-5.2");
    let started = ok(fixture.write("agent.start", args));
    let terminal = &started["terminal"]["id"];
    // This fake role has neither PTY writes nor output. The reached gate
    // therefore has no quiet-period reason to defer an admitted turn.
    fixture.report(
        &started,
        "codex_notify",
        None,
        json!({"type":"agent-turn-complete"}),
    );
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    fixture.ceiling(&account, json!(90));
    let pending = gates.wait("account.gate_pending", terminal, 1);
    assert_eq!(pending["reason"], "ceiling_reached");
    assert_eq!(fixture.tab_state(&started), "running");
    assert_eq!(gates.count("account.gate_stop"), 0);

    fixture.codex_turn_end(&started);
    let stop = gates.wait("account.gate_stop", terminal, 1);
    assert_eq!(stop["reason"], "ceiling_reached");
    fixture.wait_exited(&started);
}

#[test]
fn a_file_picked_with_tab_then_sent_stops_the_idle_role_at_its_ceiling() {
    let (mut fixture, gates, _, account, started) = codex_role(95);
    let terminal = started["terminal"]["id"].clone();
    // The launch prompt's turn ends before any gate applies.
    fixture.codex_turn_end(&started);
    // The owner picks a file suggestion with Tab and sends the prompt with Enter.
    let mut typist = Typist::attach(&fixture, &started);
    typist.type_text(&fixture, "Fixture turn on @src/ma");
    typist.type_text(&fixture, "\t");
    typist.type_text(&fixture, "\r");
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_pending", &terminal, 1);
    // One completion ends that turn, and the tab then stays quiet.
    fixture.codex_turn_end(&started);
    let stop = gates.wait("account.gate_stop", &terminal, 1);
    assert_eq!(stop["reason"], "ceiling_reached");
    fixture.wait_exited(&started);
}

#[test]
fn a_late_completion_never_stops_the_next_turn_while_it_prints() {
    let (mut fixture, gates, server, account, started) = codex_role(95);
    let terminal = started["terminal"]["id"].clone();
    fixture.reading(&account, 95, unix_seconds() + 3_600);
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_pending", &terminal, 1);
    // The owner sends the next prompt before the launch turn's completion
    // arrives, and the next turn draws its progress.
    let mut typist = Typist::attach(&fixture, &started);
    typist.type_text(&fixture, "Fixture next turn\r");
    server.printing.store(true, Ordering::SeqCst);
    fixture.codex_turn_end(&started);
    assert!(
        !gates.pending_or_stop(&terminal, 2),
        "stopped while the next turn prints"
    );
    // Well past the quiet period after the input, the turn still prints.
    std::thread::sleep(Duration::from_millis(3_000));
    assert_eq!(
        gates.count("account.gate_stop"),
        0,
        "stopped while the next turn prints"
    );
    assert_eq!(fixture.tab_state(&started), "running");
    // The next turn finishes: its output stops and its completion comes.
    server.printing.store(false, Ordering::SeqCst);
    fixture.codex_turn_end(&started);
    let stop = gates.wait("account.gate_stop", &terminal, 1);
    assert_eq!(stop["reason"], "ceiling_reached");
    fixture.wait_exited(&started);
    assert_eq!(
        fixture.tab(&started)["agent"]["gate_stop"]["gate"],
        "ceiling"
    );
}

#[test]
fn a_begun_line_keeps_a_role_over_its_ceiling_until_it_is_sent() {
    let (mut fixture, gates) = gated();
    let account = fixture.account();
    let first = fixture.start();
    fixture.verify(&first, "startup");
    let terminal = first["terminal"]["id"].clone();
    let session = first["terminal"]["agent"]["session"]["id"].clone();
    let turn = |fixture: &mut Fixture, prompt: &str| {
        let prompt = json!({"session_id":session,"prompt":prompt});
        fixture.report(&first, "claude_hook", Some("UserPromptSubmit"), prompt);
        let end = json!({"session_id":session});
        fixture.report(&first, "claude_hook", Some("Stop"), end);
    };
    fixture.ceiling(&account, json!(90));
    gates.wait("account.gate_unknown", &terminal, 1);

    let mut person = super::move_by_hand::Typist::attach(&fixture, &terminal);
    ok(person.type_text(&fixture, 1, "And the "));
    turn(
        &mut fixture,
        "<task-notification>\n<status>completed</status>\n</task-notification>",
    );
    let reset = unix_seconds() + 3_600;
    fixture.statusline(
        &first,
        "over-ceiling",
        json!({"five_hour":{"used_percentage":95,"resets_at":reset}}),
    );
    gates.wait("account.gate_pending", &terminal, 1);
    // Claude's idle report counts five seconds after the last input.
    std::thread::sleep(Duration::from_millis(5_100));
    let before = gates.count("account.gate_pending");
    fixture.idle(&first);
    gates.wait("account.gate_pending", &terminal, before + 1);
    assert_eq!(gates.count("account.gate_stop"), 0);
    assert_eq!(fixture.tab_state(&first), "running");

    ok(person.type_text(&fixture, 1, "tests\r"));
    turn(&mut fixture, "And the tests");
    std::thread::sleep(Duration::from_millis(5_100));
    fixture.idle(&first);
    gates.wait("account.gate_stop", &terminal, 1);
}
