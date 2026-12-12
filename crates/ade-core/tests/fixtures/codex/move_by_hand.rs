//! Manual Codex moves through account.move with a fake interactive client and app-server.

use ade_platform::fake::{Event, ProcCtx};
use chrono::{SecondsFormat, Utc};

use super::*;

const SESSION_ID: &str = "00000000-0000-7000-8000-000000000137";

struct MoveFixture {
    fixture: Fixture,
    source: Value,
    target: Value,
    started: Value,
    launches: mpsc::Receiver<(Environment, Vec<String>)>,
    target_method: Arc<Mutex<Option<&'static str>>>,
}

impl MoveFixture {
    fn new(source_used: u8, old_source: bool, old_target: bool) -> Self {
        let mut fixture = Fixture::new(FakeContainment::Cgroup);
        let program = fixture.bin.join("codex");
        fs::create_dir_all(&fixture.bin).unwrap();
        fs::write(&program, "").unwrap();
        let (send, launches) = mpsc::channel();
        let source_home = Arc::new(Mutex::new(None::<PathBuf>));
        let target_method = Arc::new(Mutex::new(Some("chatgpt")));
        let homes = source_home.clone();
        let method = target_method.clone();
        fixture.machine.register_program(
            &program,
            Arc::new(move |ctx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
                } else if args == ["app-server"] {
                    let home = ctx
                        .environment()
                        .get(OsStr::new("CODEX_HOME"))
                        .map(PathBuf::from);
                    let source = home.is_some() && home == *homes.lock().unwrap();
                    let method = if source {
                        Some("chatgpt")
                    } else {
                        *method.lock().unwrap()
                    };
                    serve(&ctx, if source { source_used } else { 25 }, method);
                } else {
                    send.send((ctx.environment().clone(), args)).unwrap();
                    let _ = ctx.sleep(Duration::from_secs(60));
                }
            }),
        );
        let source = create(&mut fixture, "Codex source", old_source);
        let target = create(&mut fixture, "Codex target", old_target);
        *source_home.lock().unwrap() = Some(home(&source));
        let mut args = fixture.start_args();
        args["client"] = json!("codex");
        args["account_id"] = source["id"].clone();
        let started = ok(fixture.write("agent.start", args));
        Self {
            fixture,
            source,
            target,
            started,
            launches,
            target_method,
        }
    }

    fn rollout(&self, event: Value) {
        let dir = home(&self.source).join("sessions/2026/12/12");
        fs::create_dir_all(&dir).unwrap();
        let meta = json!({"type":"session_meta","payload":{"id":SESSION_ID}});
        let row = json!({
            "type":"event_msg","timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            "payload":event,
        });
        fs::write(
            dir.join(format!("rollout-2026-12-12T00-00-00-{SESSION_ID}.jsonl")),
            format!("{meta}\n{row}\n"),
        )
        .unwrap();
    }

    fn tab(&self) -> &Value {
        &self.started["terminal"]["id"]
    }

    // The fake PTY has no native process stamp. Seed the same durable evidence as the
    // Codex SessionStart adapter. The adapter tests exercise how the hook sets it.
    fn verified(&self, generation: i64, resumed: bool) {
        let at = (Utc::now() - chrono::TimeDelta::seconds(5))
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let session = json!({
            "client":"codex","id":SESSION_ID,"bound_by":"launch","bound_at":at,
            "verification":"verified","resumable":false,
        });
        let confirmation = if resumed {
            json!({"Confirmed":{
                "generation":generation,"source":"resume","session_id":SESSION_ID,"transcript_path":null,
            }})
        } else {
            Value::Null
        };
        let mut db = self.fixture.db();
        let tx = db.transaction().unwrap();
        assert_eq!(
            tx.execute(
                "UPDATE generations SET launch = json_set(launch,
                '$.adapter.binding.session', json(?3),
                '$.adapter.confirmation', json(?4),
                '$.adapter.leased_sessions', json(?5))
             WHERE terminal_id = ?1 AND n = ?2",
                params![
                    self.tab().as_str(),
                    generation,
                    session.to_string(),
                    confirmation.to_string(),
                    json!([SESSION_ID]).to_string()
                ],
            )
            .unwrap(),
            1
        );
        tx.execute(
            "UPDATE roles SET session = ?2 WHERE id = ?1",
            params![self.started["role"]["id"].as_str(), session.to_string()],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    fn request(&mut self) -> Value {
        self.fixture.write(
            "account.move",
            json!({
                "terminal_id":self.started["terminal"]["id"],"expect_generation":1,
                "to_account_id":self.target["id"],
            }),
        )
    }

    fn refused(&mut self, reason: &str) {
        let details = failed(self.request(), "move_not_supported", false);
        assert_eq!(details["reason"], reason);
        self.still_running();
    }

    fn still_running(&mut self) {
        let tabs = self.fixture.listed();
        assert_eq!(tabs[0]["state"], "running");
        assert_eq!(tabs[0]["generation"], 1);
        assert_eq!(tabs[0]["accounts"][0]["account_id"], self.source["id"]);
        let moves: i64 = self
            .fixture
            .db()
            .query_row("SELECT COUNT(*) FROM account_moves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(moves, 0);
    }

    fn at_limit(&mut self) {
        self.verified(1, false);
        self.rollout(json!({
            "type":"task_complete","turn_id":"fixture-turn",
            "error":{"message":"Fixture limit","codex_error_info":"usage_limit_exceeded"},
        }));
    }
}

fn create(fixture: &mut Fixture, label: &str, old: bool) -> Value {
    let row = ok(fixture.write(
        "account.create",
        json!({
            "client":"codex","kind":"subscription","overage":"none","label":label,
        }),
    ))["account"]
        .clone();
    if old {
        for folder in ["sessions", "archived_sessions"] {
            let link = home(&row).join(folder);
            #[cfg(windows)]
            fs::remove_dir(&link).unwrap();
            #[cfg(not(windows))]
            fs::remove_file(&link).unwrap();
            fs::create_dir(&link).unwrap();
        }
        let shared = fixture
            .core
            .client
            .paths
            .dirs()
            .data
            .join("accounts/codex-shared/homes");
        fs::remove_dir(shared.join(row["id"].as_str().unwrap())).unwrap();
    }
    row
}

fn home(account: &Value) -> PathBuf {
    PathBuf::from(account["home"]["canonical_path"].as_str().unwrap())
}

fn serve(ctx: &ProcCtx, used: u8, method: Option<&str>) {
    let mut buffer = Vec::new();
    if line(ctx, &mut buffer).is_none() {
        return;
    }
    let _ = ctx.write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n");
    let (Some(_), Some(request)) = (line(ctx, &mut buffer), line(ctx, &mut buffer)) else {
        return;
    };
    let result = match request["method"].as_str() {
        Some("account/read") => {
            let Some(method) = method else {
                return;
            };
            json!({"requiresOpenaiAuth":true,"account":{"type":method,"planType":"plus"}})
        }
        Some("account/rateLimits/read") => json!({"rateLimits":{"limitId":"codex","primary":{
            "usedPercent":used,"windowDurationMins":300,"resetsAt":Utc::now().timestamp() + 3600,
        }}}),
        _ => return,
    };
    let _ = ctx.write_out(format!("{}\n", json!({"id":1,"result":result})).as_bytes());
}

fn line(ctx: &ProcCtx, buffer: &mut Vec<u8>) -> Option<Value> {
    loop {
        if let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let bytes: Vec<_> = buffer.drain(..=end).collect();
            return serde_json::from_slice(&bytes).ok();
        }
        match ctx.next_event(true, BOUND) {
            Ok(Event::Input(bytes)) => buffer.extend(bytes),
            _ => return None,
        }
    }
}

fn poll<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + BOUND;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_codex_role_at_its_limit_moves_to_chatgpt_and_resumes_the_same_session() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.at_limit();
    poll("resumable Codex rollout", || {
        let tab = &setup.fixture.listed()[0];
        (tab["agent"]["session"]["resumable"] == true).then_some(())
    });
    let first = setup.launches.recv_timeout(BOUND).unwrap();
    let started = ok(setup.request())["move"].clone();
    assert_eq!(started["trigger"], "manual");
    assert_eq!(started["vendor_session_id"], SESSION_ID);
    assert_eq!(started["evidence"]["signal"], "codex_usage_limit_exceeded");
    assert_eq!(
        started["evidence"]["reading"]["windows"][0]["used_percent"],
        100
    );
    let (env, args) = setup.launches.recv_timeout(BOUND).unwrap();
    assert!(
        args.windows(2).any(|pair| pair == ["resume", SESSION_ID]),
        "{args:?}"
    );
    assert_eq!(
        env.get(OsStr::new("CODEX_HOME")),
        Some(home(&setup.target).as_os_str())
    );
    let sqlite = OsStr::new("CODEX_SQLITE_HOME");
    assert!(env.get(sqlite).is_some());
    assert_eq!(env.get(sqlite), first.0.get(sqlite));
    setup.verified(2, true);
    let done = poll("completed Codex move", || {
        let row = ok(setup
            .fixture
            .read("account.move.get", json!({"move_id":started["move_id"]})))["move"]
            .clone();
        matches!(row["state"].as_str(), Some("done" | "failed")).then_some(row)
    });
    assert_eq!(done["outcome"], "moved", "{done}");
    assert!(done["carried"].is_null());
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["id"], setup.started["terminal"]["id"]);
    assert_eq!(tab["generation"], 2);
    assert_eq!(tab["accounts"][0]["account_id"], setup.target["id"]);
    assert_eq!(tab["agent"]["session"]["id"], SESSION_ID);
}

#[test]
fn old_codex_homes_are_refused_on_both_sides() {
    for (old_source, old_target) in [(true, false), (false, true)] {
        let mut setup = MoveFixture::new(100, old_source, old_target);
        setup.at_limit();
        setup.refused("plain_home");
    }
}

#[test]
fn a_codex_completion_needs_both_a_usage_limit_and_a_full_account_reading() {
    let mut no_error = MoveFixture::new(100, false, false);
    no_error.verified(1, false);
    no_error.rollout(json!({"type":"task_complete","turn_id":"fixture-turn"}));
    no_error.refused("not_at_limit");

    let mut room = MoveFixture::new(30, false, false);
    room.at_limit();
    room.refused("not_at_limit");
}

#[test]
fn a_codex_turn_in_progress_cannot_move() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.verified(1, false);
    setup.rollout(json!({"type":"task_started","turn_id":"fixture-turn"}));
    setup.refused("not_idle");
}

#[test]
fn a_verified_codex_binding_without_a_rollout_is_not_resumable_or_movable() {
    let mut setup = MoveFixture::new(100, false, false);
    setup.verified(1, false);
    let tab = &setup.fixture.listed()[0];
    assert_eq!(tab["agent"]["session"]["verification"], "verified");
    assert_eq!(tab["agent"]["session"]["resumable"], false);
    setup.refused("not_at_limit");
}

#[test]
fn a_codex_target_without_live_chatgpt_sign_in_is_refused_as_metered() {
    for method in [Some("apiKey"), None] {
        let mut setup = MoveFixture::new(100, false, false);
        setup.at_limit();
        *setup.target_method.lock().unwrap() = method;
        failed(setup.request(), "metered_target", false);
        setup.still_running();
    }
}
