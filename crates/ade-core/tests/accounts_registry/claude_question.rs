//! The one question to Claude Code about an account on which no session runs: no sign-in is lost
//! by it, and its numbers carry the time of the service (ADE-721, accounts.md 1.5 and 4.1).

use std::thread;

use super::*;
use crate::claude_answers;

/// What the core waits for a client here.
const WAIT: Duration = Duration::from_millis(1_500);
const OLD_MS: i64 = 45 * 60 * 1_000;

/// What the client gives in place of its answer.
#[derive(Clone, Copy, Debug)]
enum Fault {
    ModelCall,
    Retry,
    Unknown,
    TooLong,
    Killed,
}

/// A copy that the client saves only after its answer, as the real one does.
#[derive(Clone, Copy)]
struct Late {
    /// The age of the copy that is there until then, with the same numbers. `None`: there is none.
    before_ms: Option<i64>,
    /// `None`: it never saves one.
    after: Option<Duration>,
}

/// What the client finds in the folder, and what the service tells it.
struct Script {
    fault: Option<Fault>,
    /// The plan of the saved sign-in. `None`: the service has refused it.
    plan: Option<&'static str>,
    /// Without it the service gives no numbers.
    used: Option<u64>,
    /// How long ago the service gave them: more than nothing for the client's own copy.
    age_ms: i64,
    /// Other numbers in the copy than in the answer.
    kept: Option<u64>,
    time_field: &'static str,
    late: Option<Late>,
    /// The service has not answered yet.
    held: bool,
    /// The client stays after its answer until its input is closed or a case lets it go.
    stays: bool,
    takes: Duration,
    /// What `claude auth status` reads, which learns of a refusal only from the question.
    signed_in: bool,
}

/// What a case changes in the script, by its name.
type Change = (&'static str, fn(&mut Script));

struct Claude {
    script: Mutex<Script>,
    log: Mutex<Vec<&'static str>>,
    given: Mutex<i64>,
    /// The clients that run now, and the most that ever ran at once.
    running: Mutex<(usize, usize)>,
}

impl Claude {
    fn change(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap());
    }

    fn log(&self) -> Vec<&'static str> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self, what: &str) -> usize {
        self.log().iter().filter(|entry| **entry == what).count()
    }

    /// When the service gave the last numbers.
    fn given(&self) -> i64 {
        *self.given.lock().unwrap()
    }

    fn run(&self, ctx: &ProcCtx, args: &[String]) {
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        let what = match words.as_slice() {
            ["--version"] => {
                ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
                return;
            }
            ["auth", "login"] => return,
            ["mcp", "serve"] => {
                claude_answers::answer(ctx);
                return;
            }
            ["auth", "status"] | ["--safe-mode", "auth", "status"] => "status",
            [.., "--input-format", "stream-json"] => "question",
            _ => panic!("unexpected Claude arguments: {words:?}"),
        };
        self.log.lock().unwrap().push(what);
        {
            let mut running = self.running.lock().unwrap();
            running.0 += 1;
            running.1 = running.1.max(running.0);
        }
        let (whole, code) = if what == "status" {
            self.status(ctx)
        } else {
            (self.question(ctx), 0)
        };
        self.running.lock().unwrap().0 -= 1;
        self.log
            .lock()
            .unwrap()
            .push(if whole { "ended" } else { "cut" });
        ctx.exit(code);
    }

    /// Whether the client lived until the service had answered.
    fn answered(&self, ctx: &ProcCtx, held: bool) -> bool {
        let takes = self.script.lock().unwrap().takes;
        if !takes.is_zero() && ctx.sleep(takes).is_err() {
            return false;
        }
        while held && self.script.lock().unwrap().held {
            if ctx.sleep(Duration::from_millis(10)).is_err() {
                return false;
            }
        }
        true
    }

    fn status(&self, ctx: &ProcCtx) -> (bool, u32) {
        if !self.answered(ctx, false) {
            return (false, 1);
        }
        let signed_in = self.script.lock().unwrap().signed_in;
        let config = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
        let status = json!({
            "configDirectory": Path::new(config.unwrap()),
            "authMethod": if signed_in { "claude.ai" } else { "none" },
            "subscriptionType": signed_in.then_some("max"),
        });
        let written = ctx.write_out(status.to_string().as_bytes()).is_ok();
        (written, u32::from(!signed_in))
    }

    fn question(&self, ctx: &ProcCtx) -> bool {
        let env = ctx.environment();
        assert!(
            env.get(OsStr::new("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"))
                .is_none(),
            "with it the client never asks the service"
        );
        for switch in [
            "DISABLE_AUTOUPDATER",
            "DISABLE_TELEMETRY",
            "DISABLE_ERROR_REPORTING",
        ] {
            assert_eq!(env.get(OsStr::new(switch)), Some(OsStr::new("1")));
        }
        let Some(request) = claude_answers::request(ctx) else {
            return false;
        };
        assert_eq!(
            request["request"],
            json!({"subtype": "get_usage", "skip_behaviors": true})
        );
        if !self.answered(ctx, true) {
            return false;
        }
        let mut script = self.script.lock().unwrap();
        if let Some(fault) = script.fault {
            drop(script);
            let told = match fault {
                Fault::ModelCall => {
                    b"{\"type\":\"assistant\",\"message\":{\"model\":\"fixture-model\"}}\n".to_vec()
                }
                Fault::Retry => b"{\"type\":\"system\",\"subtype\":\"api_retry\"}\n".to_vec(),
                Fault::Unknown => b"another shape\n".to_vec(),
                Fault::TooLong => vec![b' '; 1024 * 1024 + 1],
                Fault::Killed => {
                    ctx.die_by(ade_platform::Signal::Terminate);
                    return false;
                }
            };
            return ctx.write_out(&told).is_ok();
        }
        let given = chrono::Utc::now().timestamp_millis() - script.age_ms;
        let recorded = claude_answers::Limits::recorded(given);
        let limits = |used| claude_answers::Limits {
            five_hour: (used, recorded.five_hour.1),
            ..recorded
        };
        let used = script.used.filter(|_| script.plan.is_some());
        let (mut answer, _) = limits(used.unwrap_or_default()).told();
        let told = &mut answer["response"]["response"];
        let mut saves = None;
        if let Some(used) = used {
            *self.given.lock().unwrap() = given;
            let (_, mut kept) = limits(script.kept.unwrap_or(used)).told();
            let time = kept.as_object_mut().unwrap().remove("fetchedAtMs");
            kept[script.time_field] = time.unwrap();
            if let Some(late) = script.late {
                let before = late.before_ms.map_or(Value::Null, |age| {
                    let mut before = kept.clone();
                    before[script.time_field] = json!(given - age);
                    before
                });
                claude_answers::keep(ctx, before);
                saves = late.after.map(|after| (after, kept));
            } else {
                claude_answers::keep(ctx, kept);
            }
        } else {
            told["rate_limits"] = Value::Null;
        }
        // A refused sign-in is emptied by the client that meets the refusal.
        let first_refusal = script.plan.is_none() && script.signed_in;
        script.signed_in &= script.plan.is_some();
        told["subscription_type"] = json!(script.plan);
        told["rate_limits_available"] = json!(script.plan.is_some() || first_refusal);
        drop(script);
        if !claude_answers::reply(ctx, &request, answer) {
            return false;
        }
        if let Some((after, kept)) = saves {
            if ctx.sleep(after).is_err() {
                return false;
            }
            claude_answers::keep(ctx, kept);
        }
        self.stayed(ctx)
    }

    /// As the real client, which leaves soon after its input is closed, also in the middle of a
    /// renewal.
    fn stayed(&self, ctx: &ProcCtx) -> bool {
        while self.script.lock().unwrap().stays {
            match ctx.next_event(true, Duration::from_millis(10)) {
                Ok(Event::Eof) => {
                    self.log.lock().unwrap().push("closed");
                    return true;
                }
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        true
    }
}

/// A core with one Claude Code account in a folder with a saved sign-in of `plan`. `None` on
/// Windows, where the core never asks.
fn account(plan: Option<&'static str>) -> Option<(Fixture, Arc<Claude>, String)> {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return None;
    }
    let mut fx = Fixture::start("", true);
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        format!(
            "reading_min_interval_ms = 1\nvendor_command_timeout_ms = {}\n",
            WAIT.as_millis()
        ),
    )
    .unwrap();
    fx.restart();
    let claude = Arc::new(Claude {
        script: Mutex::new(Script {
            fault: None,
            plan,
            used: Some(25),
            age_ms: 0,
            kept: None,
            time_field: "fetchedAtMs",
            late: None,
            held: false,
            stays: false,
            takes: Duration::ZERO,
            signed_in: plan.is_some(),
        }),
        log: Mutex::default(),
        given: Mutex::default(),
        running: Mutex::default(),
    });
    let double = claude.clone();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| double.run(&ctx, &args)),
    );
    let home = fx.dir("asked");
    let id = account_id(&fx.register("claude_code", &home)).to_owned();
    Some((fx, claude, id))
}

fn limits(fx: &mut Fixture, id: &str) -> Value {
    ok(fx.read("account.read_limits", json!({"account_id": id})))["reading"].clone()
}

fn check(fx: &mut Fixture, id: &str) -> Value {
    ok(fx.read("account.check_sign_in", json!({"account_id": id})))["account"]["sign_in"]["state"]
        .clone()
}

fn stored(fx: &mut Fixture, id: &str) -> Value {
    let accounts = ok(fx.read("account.list", json!({"client": "claude_code"})));
    let accounts = accounts["accounts"].as_array().unwrap();
    let account = accounts.iter().find(|account| account["id"] == id);
    account.unwrap()["sign_in"].clone()
}

fn stored_state(fx: &mut Fixture, id: &str) -> Value {
    stored(fx, id)["state"].clone()
}

/// The client answers from its copy of the last minute, and the core holds it.
fn is_held(script: &mut Script) {
    script.plan = Some("max");
    script.signed_in = true;
    script.age_ms = 30_000;
    script.stays = true;
}

/// The reading as the page of limits gets it.
fn page(fx: &Fixture, id: &str) -> Value {
    let mut connection = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(["accounts", "agents", "usage"]);
    fx.core.write(&mut *connection, &greeting);
    assert_eq!(fx.core.read(&mut *connection)["t"], "welcome");
    let result = ok(fx
        .core
        .request(&mut *connection, 20, "usage.limits", json!({})));
    let accounts = result["accounts"].as_array().unwrap();
    let account = accounts.iter().find(|account| account["account_id"] == id);
    account.unwrap()["reading"].clone()
}

fn millis(time: &Value) -> i64 {
    chrono::DateTime::parse_from_rfc3339(time.as_str().unwrap())
        .unwrap()
        .timestamp_millis()
}

#[test]
fn a_client_that_is_late_is_left_alone_and_its_answer_is_stored() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    // The question comes first at a registration too.
    assert_eq!(stored_state(&mut fx, &id), "signed_in");
    assert_eq!(claude.log(), ["question", "ended", "status", "ended"]);
    let first = limits(&mut fx, &id);
    assert_eq!(first["windows"][0]["used_percent"], 25, "{first}");
    assert_eq!(claude.count("status"), 1, "a reading runs no status");

    claude.change(|script| {
        script.held = true;
        script.used = Some(40);
    });
    assert_eq!(limits(&mut fx, &id), first, "the last reading stays");
    let view = page(&fx, &id);
    assert_eq!(view["no_new_data"], true, "{view}");
    assert_eq!(view["read_at"], first["read_at"]);
    assert_eq!(claude.count("question"), 3);

    // Nobody waits for that client again, and no second one starts beside it.
    let asked = Instant::now();
    assert_eq!(limits(&mut fx, &id), first);
    assert_eq!(check(&mut fx, &id), "signed_in");
    assert!(asked.elapsed() < WAIT, "{:?}", asked.elapsed());
    assert_eq!((claude.count("question"), claude.count("status")), (3, 1));

    claude.change(|script| script.held = false);
    let deadline = Instant::now() + Duration::from_secs(10);
    let view = loop {
        let view = page(&fx, &id);
        if view["windows"][0]["used_percent"] == 40 {
            break view;
        }
        assert!(Instant::now() < deadline, "the late answer is lost: {view}");
        thread::sleep(Duration::from_millis(20));
    };
    assert!(view["no_new_data"].is_null(), "{view}");
    assert_eq!(millis(&view["read_at"]), claude.given());
    assert_eq!(claude.count("cut"), 0, "{:?}", claude.log());
}

#[test]
fn numbers_carry_the_time_at_which_the_service_gave_them() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| script.age_ms = OLD_MS);
    let old = limits(&mut fx, &id);
    assert_eq!(millis(&old["read_at"]), claude.given(), "{old}");
    let view = page(&fx, &id);
    assert_eq!(view["state"], "stale", "{view}");
    assert_eq!(view["no_new_data"], true, "{view}");

    claude.change(|script| {
        script.age_ms = 0;
        script.used = Some(40);
    });
    let new = limits(&mut fx, &id);
    assert_eq!(millis(&new["read_at"]), claude.given(), "{new}");
    let view = page(&fx, &id);
    assert_eq!(view["state"], "fresh", "{view}");
    assert!(view["no_new_data"].is_null(), "{view}");

    // The client's copy can be older than what the core has.
    claude.change(|script| {
        script.age_ms = OLD_MS;
        script.used = Some(60);
    });
    assert_eq!(limits(&mut fx, &id), new);
    assert_eq!(page(&fx, &id)["no_new_data"], true);
}

#[test]
fn numbers_without_their_time_are_no_reading() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| script.time_field = "fetchedAt");
    assert!(limits(&mut fx, &id).is_null());
    assert_eq!(
        page(&fx, &id),
        json!({"state": "none", "why": "claude_output_unrecognised"})
    );

    claude.change(|script| script.time_field = "fetchedAtMs");
    let good = limits(&mut fx, &id);
    assert_eq!(good["windows"][0]["used_percent"], 25, "{good}");
    // The copy is of another answer, so its time says nothing of these numbers.
    claude.change(|script| {
        script.used = Some(40);
        script.kept = Some(50);
    });
    assert_eq!(limits(&mut fx, &id), good);
    assert_eq!(page(&fx, &id)["no_new_data"], true);
}

#[test]
fn a_lost_sign_in_is_expired_and_never_signed_in() {
    for op in ["account.check_sign_in", "account.read_limits"] {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        assert_eq!(stored_state(&mut fx, &id), "signed_in");
        // `claude auth status` alone would still say "signed in".
        claude.change(|script| script.plan = None);
        let before = claude.log().len();
        ok(fx.read(op, json!({"account_id": id})));
        assert_eq!(stored_state(&mut fx, &id), "expired", "{op}");
        assert_eq!(claude.log()[before], "question", "{op}");
        assert_eq!(
            page(&fx, &id),
            json!({"state": "none", "why": "signed_out"}),
            "{op}"
        );
        assert_eq!(check(&mut fx, &id), "expired", "{op}");
    }
    let (mut fx, _claude, id) = account(None).unwrap();
    assert_eq!(stored_state(&mut fx, &id), "signed_out");
}

/// `claude auth logout` in the folder leaves nothing saved, so the service refuses nothing.
#[test]
fn a_sign_in_that_a_person_ended_is_signed_out() {
    for op in ["account.check_sign_in", "account.read_limits"] {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        assert_eq!(stored_state(&mut fx, &id), "signed_in");
        claude.change(|script| {
            script.plan = None;
            script.signed_in = false;
        });
        ok(fx.read(op, json!({"account_id": id})));
        assert_eq!(stored_state(&mut fx, &id), "signed_out", "{op}");
        assert_eq!(
            page(&fx, &id),
            json!({"state": "none", "why": "signed_out"}),
            "{op}"
        );
        assert_eq!(check(&mut fx, &id), "signed_out", "{op}");
    }
}

#[test]
fn a_check_runs_the_status_only_when_nothing_is_left_to_renew() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    assert_eq!(claude.count("status"), 1);
    // The service refuses the numbers, or the client has only its copy.
    for (used, age_ms) in [(None, 0), (Some(25), OLD_MS)] {
        claude.change(|script| {
            script.used = used;
            script.age_ms = age_ms;
        });
        assert_eq!(check(&mut fx, &id), "signed_in");
        assert_eq!(claude.count("status"), 1, "{:?}", claude.log());
    }
    claude.change(|script| script.age_ms = 0);
    assert_eq!(check(&mut fx, &id), "signed_in");
    assert_eq!(claude.count("status"), 2);
}

#[test]
fn a_reading_and_a_check_never_run_two_clients_in_one_folder() {
    let Some((fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| script.takes = Duration::from_millis(200));
    let mut windows = [
        Fixture::connect_accounts(&fx.core),
        Fixture::connect_accounts(&fx.core),
        Fixture::connect_accounts(&fx.core),
    ];
    let ops = [
        "account.read_limits",
        "account.check_sign_in",
        "account.read_limits",
    ];
    for (window, op) in windows.iter_mut().zip(ops) {
        let request = json!({"t": "req", "id": 7, "op": op, "args": {"account_id": id}});
        fx.core.write(&mut **window, &request);
    }
    for window in &mut windows {
        ok(fx.core.read(&mut **window));
    }
    assert_eq!(claude.running.lock().unwrap().1, 1, "{:?}", claude.log());
    assert_eq!(claude.count("cut"), 0);
}

#[test]
fn an_orderly_stop_waits_until_the_client_has_ended() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| script.held = true);
    assert!(limits(&mut fx, &id).is_null());
    assert_eq!(
        page(&fx, &id),
        json!({"state": "none", "why": "claude_no_answer"})
    );
    assert_eq!(claude.log().last(), Some(&"question"));

    let answers = {
        let claude = claude.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(1));
            claude.change(|script| script.held = false);
        })
    };
    assert_eq!(fx.core.stop(&mut *fx.control)["code"], "shutting_down");
    assert_eq!(claude.log().last(), Some(&"ended"), "{:?}", claude.log());
    answers.join().unwrap();
}

#[test]
fn an_unknown_plan_is_asked_once_by_each_build() {
    let Some((mut fx, claude, id)) = account(Some("team")) else {
        return;
    };
    assert_eq!(stored_state(&mut fx, &id), "signed_in");
    assert_eq!(claude.log(), ["question", "ended"]);
    assert!(limits(&mut fx, &id).is_null());
    let unsupported = json!({"state": "none", "why": "claude_plan_unsupported"});
    assert_eq!(page(&fx, &id), unsupported);
    assert_eq!(claude.count("question"), 2);
    assert!(limits(&mut fx, &id).is_null());
    assert_eq!(page(&fx, &id), unsupported);
    assert_eq!(claude.count("question"), 2);

    // A person's press still has an answer.
    assert_eq!(check(&mut fx, &id), "signed_in");
    assert_eq!((claude.count("question"), claude.count("status")), (2, 1));

    // Another build of adehq can know the plan, so it asks once more.
    let changed = fx.db().execute(
        "UPDATE account_readings SET reading = json_set(reading, '$.build', 'another')
         WHERE account_id = ?1",
        [&id],
    );
    assert_eq!(changed.unwrap(), 1);
    claude.change(|script| script.plan = Some("max"));
    let reading = limits(&mut fx, &id);
    assert_eq!(reading["windows"][0]["used_percent"], 25, "{reading}");
    assert_eq!(claude.count("question"), 3);
}

/// Such a client could spend the person's plan at every reading.
#[test]
fn a_client_that_called_a_model_is_not_asked_again_by_its_version() {
    for fault in [Fault::ModelCall, Fault::Retry] {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        claude.change(|script| script.fault = Some(fault));
        let asked = claude.count("question") + 1;
        for _ in 0..2 {
            for _ in 0..2 {
                assert!(limits(&mut fx, &id).is_null(), "{fault:?}");
                assert_eq!(
                    page(&fx, &id),
                    json!({"state": "none", "why": "claude_model_call"}),
                    "{fault:?}"
                );
                assert_eq!(claude.count("question"), asked, "{fault:?}");
            }
            fx.restart();
        }
    }
}

/// It can go well the next time, but not every caller asks anew.
#[test]
fn a_client_without_a_usable_answer_is_asked_once_in_an_interval() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    // The interval as it is without a setting: a minute.
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        format!("vendor_command_timeout_ms = {}\n", WAIT.as_millis()),
    )
    .unwrap();
    fx.restart();
    let mut asked = claude.count("question");
    for (fault, why) in [
        (Fault::Unknown, "claude_output_unrecognised"),
        (Fault::TooLong, "claude_probe_failed"),
        (Fault::Killed, "claude_probe_failed"),
    ] {
        claude.change(|script| script.fault = Some(fault));
        // The question before this one is longer ago than the interval.
        fx.db()
            .execute(
                "UPDATE account_readings SET read_at = 0 WHERE account_id = ?1",
                [&id],
            )
            .unwrap();
        asked += 1;
        for _ in 0..3 {
            assert!(limits(&mut fx, &id).is_null(), "{fault:?}");
            assert_eq!(claude.count("question"), asked, "{fault:?}");
        }
        let nothing = json!({"state": "none", "why": why});
        assert_eq!(page(&fx, &id), nothing, "{fault:?}");
    }
}

/// The client can be renewing the sign-in when it answers from its own copy, and loses it when it
/// leaves. Without a time that can be right nobody knows that it did not.
#[test]
fn a_client_whose_answer_can_be_its_copy_is_held_and_nobody_waits_for_it() {
    let changes: [Change; 5] = [
        ("a copy", |script| script.age_ms = 30_000),
        ("no copy", |script| {
            script.late = Some(Late {
                before_ms: None,
                after: None,
            });
        }),
        ("no time", |script| script.time_field = "fetchedAt"),
        ("another answer's time", |script| script.kept = Some(50)),
        ("a time ahead", |script| script.age_ms = -60_000),
    ];
    for (what, change) in changes {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        claude.change(|script| {
            script.stays = true;
            change(script);
        });
        let reading = limits(&mut fx, &id);
        if what == "a copy" {
            assert_eq!(millis(&reading["read_at"]), claude.given(), "{reading}");
        } else {
            assert!(reading.is_null(), "{what}: {reading}");
        }
        // Whoever comes next gets what is known, and no second client starts.
        let again = limits(&mut fx, &id);
        assert_eq!(again, reading, "{what}");
        assert_eq!(check(&mut fx, &id), "signed_in", "{what}");
        let log = ["question", "ended", "status", "ended", "question"];
        assert_eq!(claude.log(), log, "{what}");

        claude.change(|script| script.stays = false);
        let deadline = Instant::now() + Duration::from_secs(10);
        while claude.log().len() == log.len() {
            assert!(Instant::now() < deadline, "{what}: it does not end");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(claude.log()[log.len()..], ["ended"], "{what}");
    }
}

/// An answer of the service comes after the renewal, and so does an old copy when the service gives
/// nothing new.
#[test]
fn a_client_with_nothing_left_to_renew_may_leave_at_once() {
    let changes: [Change; 3] = [
        ("new numbers", |_| {}),
        ("an old copy", |script| script.age_ms = OLD_MS),
        ("no numbers", |script| script.used = None),
    ];
    for (what, change) in changes {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        claude.change(|script| {
            script.stays = true;
            change(script);
        });
        limits(&mut fx, &id);
        let log = claude.log();
        assert_eq!(log[4..], ["question", "closed", "ended"], "{what}");
    }
}

/// The client answers before it saves the time of the numbers, so the core looks for it until it is
/// there. A new one shows that nothing is left to renew.
#[test]
fn new_numbers_get_the_time_that_the_client_saves_after_its_answer() {
    for before_ms in [Some(OLD_MS), None] {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        claude.change(|script| {
            script.stays = true;
            script.late = Some(Late {
                before_ms,
                after: Some(Duration::from_millis(200)),
            });
        });
        let reading = limits(&mut fx, &id);
        assert!(!reading.is_null(), "{before_ms:?}: no numbers");
        assert_eq!(
            millis(&reading["read_at"]),
            claude.given(),
            "{before_ms:?}: {reading}"
        );
        let log = claude.log();
        assert_eq!(log[4..], ["question", "closed", "ended"], "{before_ms:?}");
    }
}

/// Numbers that the service gave before the question say nothing of the sign-in now, so
/// `claude auth status` could still begin a renewal and lose it.
#[test]
fn a_copy_of_the_last_minute_is_no_proof_of_the_sign_in() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| script.age_ms = 30_000);
    assert_eq!(check(&mut fx, &id), "signed_in");
    assert_eq!(claude.count("status"), 1, "{:?}", claude.log());
}

/// It can still lose the sign-in whose plan it has named.
#[test]
fn a_check_takes_nothing_from_a_client_that_is_held() {
    for state in ["signed_in", "expired"] {
        let Some((mut fx, claude, id)) = account(Some("max")) else {
            return;
        };
        if state == "expired" {
            claude.change(|script| script.plan = None);
            check(&mut fx, &id);
        }
        let before = stored(&mut fx, &id);
        assert_eq!(before["state"], state);
        claude.change(is_held);
        let asked = claude.log().len();
        // The first check asks the client itself, and the next one finds it held.
        for _ in 0..2 {
            assert_eq!(check(&mut fx, &id), state);
            assert_eq!(stored(&mut fx, &id), before, "its time stays too");
        }
        assert_eq!(claude.log()[asked..], ["question"], "{state}");
        claude.change(|script| script.stays = false);
    }
}

/// `claude auth login` has ended with 0, so nothing is left to renew or to lose.
#[test]
fn a_new_sign_in_counts_beside_a_client_that_is_held() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| script.plan = None);
    assert_eq!(check(&mut fx, &id), "expired");
    claude.change(is_held);
    assert_eq!(check(&mut fx, &id), "expired");
    ok(fx.write("account.sign_in", json!({"account_id": id})));
    home_moves::wait_until(|| stored_state(&mut fx, &id) == "signed_in");
    assert_eq!(claude.log().last(), Some(&"question"), "it is still held");
    claude.change(|script| script.stays = false);
}

/// Otherwise the folder would stay unknown until somebody presses once more.
#[test]
fn a_folder_of_which_nothing_is_known_takes_the_word_of_a_held_client() {
    let Some((mut fx, claude, _)) = account(Some("max")) else {
        return;
    };
    let replaced = fx.register("claude_code", &fx.dir("replaced"));
    assert_eq!(replaced["sign_in"]["state"], "signed_in");
    home_moves::restore_elsewhere(&fx, &replaced);
    claude.change(is_held);
    let row = home_moves::press(&mut fx, &replaced);
    assert_eq!(row["sign_in"]["state"], "signed_in", "{row}");
    assert_eq!(claude.log().last(), Some(&"question"), "it is held");

    let added = fx.register("claude_code", &fx.dir("added"));
    assert_eq!(added["sign_in"]["state"], "signed_in", "{added}");
    assert_eq!(claude.log().last(), Some(&"question"), "it is held");
    claude.change(|script| script.stays = false);
}

#[test]
fn an_orderly_stop_waits_for_a_client_that_is_held() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    claude.change(|script| {
        script.stays = true;
        script.age_ms = 30_000;
    });
    assert!(!limits(&mut fx, &id).is_null());
    let ends = {
        let claude = claude.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(1));
            claude.change(|script| script.stays = false);
        })
    };
    assert_eq!(fx.core.stop(&mut *fx.control)["code"], "shutting_down");
    assert_eq!(claude.log()[4..], ["question", "ended"]);
    ends.join().unwrap();
}

#[test]
fn ade_971_core_reports_readiness_before_the_held_client_ends() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // The Claude limits question exercised here is enabled on Unix.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let (mut fx, claude, id) = account(Some("max")).expect("the Claude fixture is available");
    claude.change(|script| {
        script.stays = true;
        script.age_ms = 30_000;
    });
    assert!(!limits(&mut fx, &id).is_null());
    let lifetime = fx.core.client.lifetime.clone();
    let old = lifetime.running().unwrap().unwrap().process;
    let stopping = {
        let lifetime = lifetime.clone();
        thread::spawn(move || lifetime.stop(Duration::from_secs(20)))
    };
    assert_eq!(fx.core.read(&mut *fx.control)["code"], "shutting_down");
    let until = Instant::now() + Duration::from_secs(5);
    let ready = loop {
        let record = lifetime.running().unwrap().expect("holder is alive");
        assert_eq!(record.process, old);
        if let Some(ready) = record.shutdown_ready {
            break ready;
        }
        if Instant::now() >= until {
            claude.change(|script| script.stays = false);
            stopping.join().unwrap().unwrap();
            panic!("the core never reported shutdown readiness");
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(ready.held_client.as_deref(), Some("claude_code"));
    assert_eq!(claude.log().last(), Some(&"question"));
    assert!(matches!(
        fx.machine.another_instance().lifetime.acquire_instance(),
        Err(ade_platform::PlatformError::AlreadyRunning { .. })
    ));
    claude.change(|script| script.stays = false);
    assert_eq!(
        stopping.join().unwrap().unwrap(),
        ade_platform::Stopped::Graceful
    );
    assert_eq!(claude.log().last(), Some(&"ended"));
}

/// A version with no limits question exercises the status command on every platform.
fn status_client(fx: &Fixture, status: impl Fn(&ProcCtx) + Send + Sync + 'static) {
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.300 (Claude Code)\n").unwrap();
            } else if args == ["auth", "login"] {
                ctx.exit(0);
            } else if args == ["mcp", "serve"] {
                claude_answers::answer(&ctx);
            } else {
                assert_eq!(args, ["auth", "status"]);
                status(&ctx);
            }
        }),
    );
}

fn status(ctx: &ProcCtx, method: &str, expiry: Option<i64>, code: u32) {
    let config = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
    let answer = json!({
        "configDirectory":Path::new(config.unwrap()),"authMethod":method,"loginExpiresAt":expiry
    });
    ctx.write_out(answer.to_string().as_bytes()).unwrap();
    ctx.exit(code);
}

fn listed(fx: &mut Fixture) -> Value {
    let rows = ok(fx.read("account.list", json!({"client":"claude_code"})));
    rows["accounts"][0].clone()
}

/// The session's status line gave the numbers independently of the sign-in check.
fn with_reading() -> (Fixture, Value) {
    let mut fx = Fixture::start("", true);
    status_client(&fx, |ctx| status(ctx, "claude.ai", None, 0));
    let account = fx.register("claude_code", &fx.dir("status-only"));
    assert_eq!(account["sign_in"]["state"], "signed_in");
    let at = chrono::Utc::now() - chrono::Duration::minutes(2);
    let reading = json!({
        "source":"claude_statusline","read_at":at.to_rfc3339(),"verdict":"room",
        "windows":[{"name":"five_hour","used_percent":25,"window_minutes":300,
                    "resets_at":(at + chrono::Duration::hours(1)).to_rfc3339(),"reached":false}]
    });
    fx.db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
            params![
                account_id(&account),
                reading.to_string(),
                at.timestamp_millis()
            ],
        )
        .unwrap();
    let before = listed(&mut fx);
    assert_eq!(before["limits"]["read_at"], reading["read_at"]);
    assert!(before["sign_in"]["checked_at"].is_string());
    (fx, before)
}

fn checked(fx: &mut Fixture, before: &Value) -> Value {
    let response = fx.read("account.check_sign_in", json!({"account_id":before["id"]}));
    ok(response)["account"].clone()
}

fn expect_kept(fx: &mut Fixture, before: &Value) {
    let result = checked(fx, before);
    assert_eq!(
        result["sign_in"], before["sign_in"],
        "the check must return the old time"
    );
    assert_eq!(result["limits"], before["limits"]);
    let stored = listed(fx);
    assert_eq!(stored["sign_in"], before["sign_in"]);
    assert_eq!(stored["limits"], before["limits"]);
}

#[test]
fn one_failed_status_keeps_both_times_and_the_reading_after_restart() {
    let (mut fx, before) = with_reading();
    status_client(&fx, |ctx| ctx.exit(1));
    expect_kept(&mut fx, &before);
    fx.restart();
    let stored = listed(&mut fx);
    assert_eq!(stored["sign_in"], before["sign_in"]);
    assert_eq!(stored["limits"], before["limits"]);
}

#[test]
fn a_client_that_did_not_start_keeps_the_sign_in_and_reading() {
    let (mut fx, before) = with_reading();
    fx.machine.move_program(
        fx._root.path().join("bin/claude"),
        fx._root.path().join("away"),
    );
    expect_kept(&mut fx, &before);
}

#[test]
fn a_cut_off_status_keeps_the_sign_in_and_reading() {
    let (mut fx, before) = with_reading();
    status_client(&fx, |ctx| {
        ctx.write_out(b"{\"authMethod\":").unwrap();
        ctx.die_by(ade_platform::Signal::Kill);
    });
    expect_kept(&mut fx, &before);
}

#[test]
fn several_failed_checks_keep_the_reading_until_a_real_sign_out() {
    let (mut fx, before) = with_reading();
    for (code, bytes) in [(1, "error"), (0, "{"), (2, "")] {
        status_client(&fx, move |ctx| {
            ctx.write_out(bytes.as_bytes()).unwrap();
            ctx.exit(code);
        });
        expect_kept(&mut fx, &before);
    }
    status_client(&fx, |ctx| status(ctx, "none", None, 1));
    let result = checked(&mut fx, &before);
    assert_eq!(result["sign_in"]["state"], "signed_out");
    assert!(result["limits"].is_null());
    assert!(listed(&mut fx)["limits"].is_null());
}

#[test]
fn a_status_for_the_wrong_or_an_unnamed_home_keeps_the_stored_answer() {
    let (mut fx, before) = with_reading();
    let other = fx.dir("other-home");
    status_client(&fx, move |ctx| {
        let answer = json!({"configDirectory":other,"authMethod":"none"});
        ctx.write_out(answer.to_string().as_bytes()).unwrap();
        ctx.exit(1);
    });
    expect_kept(&mut fx, &before);
    status_client(&fx, |ctx| {
        ctx.write_out(br#"{"authMethod":"none"}"#).unwrap();
        ctx.exit(1);
    });
    expect_kept(&mut fx, &before);
}

#[test]
fn a_failed_check_of_an_unknown_account_keeps_its_first_check_time() {
    let mut fx = Fixture::without_program("claude");
    let before = fx.register("claude_code", &fx.dir("unknown"));
    assert_eq!(before["sign_in"]["state"], "unknown");
    assert!(before["sign_in"]["checked_at"].is_string());
    home_moves::wait_until(|| {
        chrono::Utc::now().timestamp_millis() > millis(&before["sign_in"]["checked_at"])
    });
    expect_kept(&mut fx, &before);
}

#[test]
fn a_failed_manual_check_keeps_a_known_sign_out_or_expiry() {
    for (method, expiry, code, state) in [
        ("none", None, 1, "signed_out"),
        ("claude.ai", Some(0), 0, "expired"),
    ] {
        let (mut fx, before) = with_reading();
        status_client(&fx, move |ctx| status(ctx, method, expiry, code));
        let ended = checked(&mut fx, &before);
        assert_eq!(ended["sign_in"]["state"], state);
        status_client(&fx, |ctx| ctx.exit(1));
        expect_kept(&mut fx, &ended);
    }
}

#[test]
fn a_new_method_or_an_expiry_still_clears_the_reading() {
    for (method, expiry, expected) in [
        ("api_key", None, "signed_in"),
        ("claude.ai", Some(0), "expired"),
    ] {
        let (mut fx, before) = with_reading();
        status_client(&fx, move |ctx| status(ctx, method, expiry, 0));
        let result = checked(&mut fx, &before);
        assert_eq!(result["sign_in"]["state"], expected);
        assert_eq!(result["sign_in"]["method"], method);
        assert!(result["limits"].is_null());
        assert!(listed(&mut fx)["limits"].is_null());
    }
}

#[test]
fn a_refused_sign_in_still_expires_and_loses_its_reading() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    assert!(limits(&mut fx, &id).is_object());
    claude.change(|script| script.plan = None);
    assert_eq!(check(&mut fx, &id), "expired");
    assert!(listed(&mut fx)["limits"].is_null());
}

/// Wait for the successful login tab's follow-up check, then try a bound shell.
fn login_then_failed_status(fx: &mut Fixture, before: &Value) {
    status_client(fx, |ctx| ctx.exit(1));
    let (mut events, _) = fx.watch(&["accounts"]);
    ok(fx.write("account.sign_in", json!({"account_id":before["id"]})));
    let event = fx.core.read(&mut *events);
    assert_eq!(event["name"], "account.updated");
    let result = listed(fx);
    assert_eq!(event["data"]["account"]["sign_in"], result["sign_in"]);
    assert_eq!(result["sign_in"]["state"], "unknown");
    assert!(result["sign_in"]["checked_at"].is_string());
    let shell = ok(fx.write(
        "terminal.create",
        json!({
            "cwd":{"kind":"path","path":before["home"]["path"]},
            "accounts":[{"client":"claude_code","account_id":before["id"],"resolved_by":"explicit"}]
        }),
    ));
    assert_eq!(shell["terminal"]["accounts"][0]["account_id"], before["id"]);
}

#[test]
fn a_successful_login_after_sign_out_allows_a_start_even_when_status_fails() {
    let mut fx = Fixture::start("", true);
    let before = fx.register("claude_code", &fx.dir("signed-out"));
    assert_eq!(before["sign_in"]["state"], "signed_out");
    login_then_failed_status(&mut fx, &before);
}

#[test]
fn a_successful_login_after_expiry_allows_a_start_even_when_status_fails() {
    let (mut fx, before) = with_reading();
    status_client(&fx, |ctx| status(ctx, "claude.ai", Some(0), 0));
    let expired = checked(&mut fx, &before);
    assert_eq!(expired["sign_in"]["state"], "expired");
    login_then_failed_status(&mut fx, &expired);
}

/// A sign-in may have completed in the browser before the tab ended. The first failed status
/// after it must leave a new observation, even when the previous state was already unknown.
fn check_after_login_tab(mut fx: Fixture, before: Value, exit: Option<u32>) {
    let id = account_id(&before);
    let old_time = millis(&before["sign_in"]["checked_at"]);
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > old_time);
    let asked = Arc::new(AtomicBool::new(false));
    let status_asked = asked.clone();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.300 (Claude Code)\n").unwrap();
            } else if args == ["auth", "login"] {
                if let Some(code) = exit {
                    ctx.exit(code);
                } else {
                    while let Ok(event) = ctx.next_event(true, Duration::from_secs(10)) {
                        if matches!(event, Event::Signal(_) | Event::Eof) {
                            break;
                        }
                    }
                }
            } else {
                assert_eq!(args, ["auth", "status"]);
                status_asked.store(true, Ordering::Release);
                ctx.exit(1);
            }
        }),
    );
    let (mut events, _) = fx.watch(&["accounts"]);
    let login = ok(fx.write("account.sign_in", json!({"account_id":id})));
    if exit.is_none() {
        ok(fx.write(
            "terminal.close",
            json!({"terminal_id":login["terminal_id"]}),
        ));
    }
    home_moves::wait_until(|| asked.load(Ordering::Acquire));
    let until = Instant::now() + Duration::from_secs(10);
    let mut stored = listed(&mut fx);
    while stored["sign_in"] == before["sign_in"] && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
        stored = listed(&mut fx);
    }
    assert_eq!(
        stored["sign_in"]["state"], "unknown",
        "the former sign-in survived the tab"
    );
    assert!(millis(&stored["sign_in"]["checked_at"]) > old_time);
    assert!(
        stored["limits"].is_null(),
        "the former reading survived the tab"
    );
    let event = statusline_event(&fx, &mut *events, id);
    assert_eq!(event["sign_in"], stored["sign_in"]);
    assert!(event["limits"].is_null());
    expect_kept(&mut fx, &stored);

    status_client(&fx, |ctx| status(ctx, "claude.ai", None, 0));
    assert_eq!(checked(&mut fx, &stored)["sign_in"]["state"], "signed_in");
    let (_, role) = project_and_role(&fx.db());
    let home = fx.canonical_home(&before);
    let cwd = fx.dir("new-session");
    let mut session = StatuslineSession::new(&mut fx, &cwd, &home, id, &role);
    let mut adapter = connect_statusline(&fx);
    session.confirm(&fx, &mut *adapter);
    session.payload["cost"]["total_api_duration_ms"] = json!(20);
    session.payload["rate_limits"] =
        json!({"five_hour":{"used_percentage":35,"resets_at":4102444800_i64}});
    session.report(&fx, &mut *adapter);
    home_moves::wait_until(|| {
        listed(&mut fx)["limits"]["windows"][0]["used_percent"].as_f64() == Some(35.0)
    });
    let renewed = listed(&mut fx);
    assert_eq!(renewed["sign_in"]["state"], "signed_in");
    assert_ne!(renewed["limits"]["read_at"], before["limits"]["read_at"]);
}

#[test]
fn a_successful_login_clears_the_former_reading_when_status_fails() {
    let (fx, before) = with_reading();
    check_after_login_tab(fx, before, Some(0));
}

#[test]
fn a_nonzero_login_exit_clears_the_former_reading_when_status_fails() {
    let (fx, before) = with_reading();
    check_after_login_tab(fx, before, Some(1));
}

#[test]
fn closing_the_login_tab_clears_the_former_reading_when_status_fails() {
    let (fx, before) = with_reading();
    check_after_login_tab(fx, before, None);
}

#[test]
fn a_login_clears_a_restored_reading_even_when_the_sign_in_was_unknown() {
    let (mut fx, before) = with_reading();
    let home = fx.canonical_home(&before);
    ok(fx.write("account.remove", json!({"account_id":before["id"]})));
    status_client(&fx, |ctx| ctx.exit(1));
    let restored = fx.register("claude_code", &home);
    assert_eq!(restored["id"], before["id"]);
    assert_eq!(restored["sign_in"]["state"], "unknown");
    assert_eq!(restored["limits"], before["limits"]);
    check_after_login_tab(fx, restored, Some(0));
}

/// The status answers with the same method for both people. It carries no identity.
fn same_method_after_login(close: bool) -> (Fixture, Value) {
    let (mut fx, before) = with_reading();
    let id = account_id(&before);
    let old_time = millis(&before["sign_in"]["checked_at"]);
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > old_time);
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.300 (Claude Code)\n").unwrap();
            } else if args == ["auth", "login"] {
                if close {
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, Duration::from_secs(10))
                    {}
                } else {
                    ctx.exit(0);
                }
            } else {
                assert_eq!(args, ["auth", "status"]);
                status(&ctx, "claude.ai", None, 0);
            }
        }),
    );
    let (mut events, _) = fx.watch(&["accounts"]);
    let login = ok(fx.write("account.sign_in", json!({"account_id":id})));
    if close {
        ok(fx.write(
            "terminal.close",
            json!({"terminal_id":login["terminal_id"]}),
        ));
    }
    let event = statusline_event(&fx, &mut *events, id);
    let stored = listed(&mut fx);
    assert_eq!(stored["sign_in"], event["sign_in"]);
    assert_eq!(stored["sign_in"]["state"], "signed_in");
    assert_eq!(stored["sign_in"]["method"], "claude.ai");
    assert!(stored["sign_in"]["identity"].is_null());
    assert!(millis(&stored["sign_in"]["checked_at"]) > old_time);
    assert!(
        stored["limits"].is_null(),
        "the previous person's reading survived the login"
    );
    assert!(event["limits"].is_null());
    (fx, before)
}

#[test]
fn a_successful_login_replaces_the_reading_even_with_the_same_method() {
    let (mut fx, before) = same_method_after_login(false);
    let (_, role) = project_and_role(&fx.db());
    let home = fx.canonical_home(&before);
    let cwd = fx.dir("new-session");
    let mut session = StatuslineSession::new(&mut fx, &cwd, &home, account_id(&before), &role);
    let mut adapter = connect_statusline(&fx);
    session.confirm(&fx, &mut *adapter);
    session.payload["cost"]["total_api_duration_ms"] = json!(20);
    session.payload["rate_limits"] =
        json!({"five_hour":{"used_percentage":35,"resets_at":4102444800_i64}});
    session.report(&fx, &mut *adapter);
    home_moves::wait_until(|| {
        listed(&mut fx)["limits"]["windows"][0]["used_percent"].as_f64() == Some(35.0)
    });
    assert_ne!(
        listed(&mut fx)["limits"]["read_at"],
        before["limits"]["read_at"]
    );
}

#[test]
fn a_closed_login_tab_with_only_status_discards_the_former_reading() {
    same_method_after_login(true);
}

#[test]
fn a_closed_login_tab_keeps_the_numbers_its_own_question_just_gave() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    let old = limits(&mut fx, &id);
    assert_eq!(old["windows"][0]["used_percent"], 25);
    let checked_at = millis(&stored(&mut fx, &id)["checked_at"]);
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > millis(&old["read_at"]));
    let questions = claude.count("question");
    claude.change(|script| script.used = Some(40));
    let double = claude.clone();
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            if args == ["auth", "login"] {
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, Duration::from_secs(10))
                {}
            } else {
                double.run(&ctx, &args);
            }
        }),
    );
    let login = ok(fx.write("account.sign_in", json!({"account_id":id})));
    ok(fx.write(
        "terminal.close",
        json!({"terminal_id":login["terminal_id"]}),
    ));
    home_moves::wait_until(|| millis(&stored(&mut fx, &id)["checked_at"]) > checked_at);
    assert_eq!(claude.count("question"), questions + 1);
    let row = listed(&mut fx);
    assert_eq!(row["sign_in"]["state"], "signed_in");
    assert_eq!(row["limits"]["windows"][0]["used_percent"], 40);
    assert_eq!(millis(&row["limits"]["read_at"]), claude.given());
    assert_ne!(row["limits"]["read_at"], old["read_at"]);
}

#[test]
fn a_successful_login_asks_for_new_numbers_without_a_manual_read() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    let old = limits(&mut fx, &id);
    assert_eq!(old["windows"][0]["used_percent"], 25);
    let given = millis(&old["read_at"]);
    assert_eq!(given, claude.given());
    let questions = claude.count("question");
    let statuses = claude.count("status");
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > given);
    assert!(chrono::Utc::now().timestamp_millis() - given < 65_000);
    claude.change(|script| script.used = Some(40));
    let (mut events, _) = fx.watch(&["accounts"]);
    ok(fx.write("account.sign_in", json!({"account_id":id})));
    let login = statusline_event(&fx, &mut *events, &id);
    assert_eq!(login["sign_in"]["state"], "signed_in");
    assert!(
        login["limits"].is_null(),
        "the login published the former person's numbers"
    );
    home_moves::wait_until(|| listed(&mut fx)["limits"]["windows"][0]["used_percent"] == 40);
    let reading = statusline_event(&fx, &mut *events, &id);
    assert_eq!(reading["sign_in"], login["sign_in"]);
    assert_eq!(reading["limits"], listed(&mut fx)["limits"]);
    assert_eq!(millis(&reading["limits"]["read_at"]), claude.given());
    assert!(claude.given() > given);
    assert_eq!(claude.count("status"), statuses + 1);
    assert_eq!(claude.count("question"), questions + 1);
}

#[test]
fn a_login_rejects_a_cached_reading_on_both_the_automatic_and_the_next_read() {
    let Some((mut fx, claude, id)) = account(Some("max")) else {
        return;
    };
    let old = limits(&mut fx, &id);
    assert_eq!(old["windows"][0]["used_percent"], 25);
    let given = millis(&old["read_at"]);
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > given);
    let questions = claude.count("question");
    // The client has only a saved copy from before the login, too old to hold the folder.
    claude.change(|script| script.age_ms = OLD_MS);
    let (mut events, _) = fx.watch(&["accounts"]);
    ok(fx.write("account.sign_in", json!({"account_id":id})));
    let login = statusline_event(&fx, &mut *events, &id);
    assert_eq!(login["sign_in"]["state"], "signed_in");
    let checked_at = millis(&login["sign_in"]["checked_at"]);
    // A completed automatic read has published its failure or its numbers before we ask again.
    if login["limits"].is_null() {
        let automatic = statusline_event(&fx, &mut *events, &id);
        assert!(
            automatic["limits"].is_null(),
            "the automatic read took the old copy"
        );
    }
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > checked_at);
    let ordinary = limits(&mut fx, &id);
    assert!(
        ordinary.is_null(),
        "the next read took a copy from before the login"
    );
    assert!(login["limits"].is_null());
    assert!(listed(&mut fx)["limits"].is_null());
    assert_eq!(claude.count("question"), questions + 2);
    assert!(claude.given() < given);
    claude.change(|script| {
        script.age_ms = 0;
        script.used = Some(40);
    });
    let asked = chrono::Utc::now().timestamp_millis();
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > asked);
    let fresh = limits(&mut fx, &id);
    assert_eq!(fresh["windows"][0]["used_percent"], 40);
    assert_eq!(millis(&fresh["read_at"]), claude.given());
    assert!(claude.given() > checked_at);
    assert_eq!(listed(&mut fx)["limits"], fresh);
}
