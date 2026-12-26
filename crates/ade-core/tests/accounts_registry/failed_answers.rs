//! Sign-in checks through the registry, with separate client processes for each answer.
use super::*;

fn listed(fx: &mut Fixture, account: &Value) -> Value {
    let rows = ok(fx.read("account.list", json!({"client":account["client"]})));
    rows["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account["id"])
        .unwrap()
        .clone()
}

fn checked(fx: &mut Fixture, account: &Value) -> Value {
    ok(fx.read("account.check_sign_in", json!({"account_id":account["id"]})))["account"].clone()
}

fn unchanged(fx: &mut Fixture, before: &Value) {
    let answer = checked(fx, before);
    for row in [answer, listed(fx, before)] {
        assert_eq!(
            row["sign_in"], before["sign_in"],
            "the check must keep the sign-in and its time"
        );
        assert_eq!(
            row["limits"], before["limits"],
            "the check must keep the source, windows and reading time"
        );
    }
}

fn next_check(before: &Value) {
    let at =
        chrono::DateTime::parse_from_rfc3339(before["sign_in"]["checked_at"].as_str().unwrap())
            .unwrap();
    home_moves::wait_until(|| chrono::Utc::now().timestamp_millis() > at.timestamp_millis());
}

fn codex_answer(fx: &Fixture, account: Value, requires_auth: bool) {
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["app-server"]);
        match codex_request(&ctx)["method"].as_str().unwrap() {
            "account/read" => codex_reply(&ctx, json!({"account":account,"requiresOpenaiAuth":requires_auth})),
            "account/rateLimits/read" => codex_reply(&ctx, json!({"rateLimits":{
                "limitId":"codex",
                "primary":{"usedPercent":17,"windowDurationMins":300,"resetsAt":4102444800_i64},
                "secondary":{"usedPercent":32,"windowDurationMins":10080,"resetsAt":4102444800_i64}
            }})),
            other => panic!("Unexpected Codex request {other}"),
        }
    });
}

fn codex_with_reading() -> (Fixture, Value) {
    let mut fx = Fixture::new();
    codex_answer(
        &fx,
        json!({"type":"chatgpt","email":"first@example.invalid","planType":"pro"}),
        true,
    );
    let home = fx.dir("codex-home");
    let account = fx.register("codex", &home);
    assert_eq!(account["sign_in"]["state"], "signed_in");
    assert_eq!(account["sign_in"]["identity"], "first@example.invalid");
    assert_eq!(account["sign_in"]["plan"], "pro");
    let read = ok(fx.read("account.read_limits", json!({"account_id":account["id"]})));
    assert_eq!(read["reading"]["source"], "codex_app_server");
    let before = listed(&mut fx, &account);
    assert_eq!(before["limits"], read["reading"]);
    next_check(&before);
    (fx, before)
}

#[test]
fn codex_keeps_both_times_through_failed_checks_until_sign_out() {
    let (mut fx, before) = codex_with_reading();
    for reply in [
        b"{\"id\":1,\"error\":{\"code\":-1}}\n".as_slice(),
        b"not json\n",
        b"{\"id\":1,\"result\":{\"account\":null}}\n",
        b"{\"id\":1,\"result\":",
    ] {
        fx.fake_codex(move |ctx, _| {
            assert_eq!(codex_request(&ctx)["method"], "account/read");
            ctx.write_out(reply).unwrap();
            ctx.exit(1);
        });
        unchanged(&mut fx, &before);
    }
    fx.restart();
    let restored = listed(&mut fx, &before);
    assert_eq!(restored["sign_in"], before["sign_in"]);
    assert_eq!(restored["limits"], before["limits"]);
    codex_answer(&fx, Value::Null, true);
    let ended = checked(&mut fx, &before);
    assert_eq!(ended["sign_in"]["state"], "signed_out");
    assert!(ended["limits"].is_null());
    fx.fake_codex(|ctx, _| ctx.exit(1));
    unchanged(&mut fx, &ended);
}

#[test]
fn missing_codex_keeps_the_saved_account_and_reading() {
    let (mut fx, before) = codex_with_reading();
    fx.machine.move_program(
        fx._root.path().join("bin/codex"),
        fx._root.path().join("away"),
    );
    unchanged(&mut fx, &before);
}

#[test]
fn codex_keeps_the_reading_after_a_deadline_or_an_oversized_reply() {
    let (mut fx, before) = codex_with_reading();
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        "vendor_command_timeout_ms = 500\n",
    )
    .unwrap();
    fx.restart();
    fx.fake_codex(|ctx, _| {
        assert_eq!(codex_request(&ctx)["method"], "account/read");
        let _ = ctx.next_event(false, Duration::from_secs(30));
    });
    unchanged(&mut fx, &before);
    fx.fake_codex(|ctx, _| {
        assert_eq!(codex_request(&ctx)["method"], "account/read");
        let _ = ctx.write_out(&vec![b' '; 1024 * 1024]);
    });
    unchanged(&mut fx, &before);
}

#[test]
fn codex_still_discards_the_reading_for_another_provider_person_or_method() {
    for (answer, requires_auth, expected) in [
        (Value::Null, false, "unknown"),
        (
            json!({"type":"chatgpt","email":"second@example.invalid","planType":"pro"}),
            true,
            "signed_in",
        ),
        (
            json!({"type":"apiKey","email":"first@example.invalid","planType":"pro"}),
            true,
            "signed_in",
        ),
    ] {
        let (mut fx, before) = codex_with_reading();
        codex_answer(&fx, answer, requires_auth);
        let changed = checked(&mut fx, &before);
        assert_eq!(changed["sign_in"]["state"], expected);
        assert_ne!(
            changed["sign_in"]["checked_at"],
            before["sign_in"]["checked_at"]
        );
        assert!(changed["limits"].is_null());
        assert!(listed(&mut fx, &before)["limits"].is_null());
    }
}

#[test]
fn codex_login_tabs_clear_the_former_reading_even_without_an_answer() {
    for exit in [Some(0), Some(1), None] {
        let (mut fx, before) = codex_with_reading();
        let asked = Arc::new(AtomicBool::new(false));
        let called = asked.clone();
        fx.fake_codex(move |ctx, args| {
            if args == ["login"] {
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
                assert_eq!(args, ["app-server"]);
                assert_eq!(codex_request(&ctx)["method"], "account/read");
                called.store(true, Ordering::Release);
                ctx.exit(1);
            }
        });
        let login = ok(fx.write("account.sign_in", json!({"account_id":before["id"]})));
        if exit.is_none() {
            ok(fx.write(
                "terminal.close",
                json!({"terminal_id":login["terminal_id"]}),
            ));
        }
        home_moves::wait_until(|| asked.load(Ordering::Acquire));
        home_moves::wait_until(|| listed(&mut fx, &before)["sign_in"] != before["sign_in"]);
        let after = listed(&mut fx, &before);
        assert_eq!(after["sign_in"]["state"], "unknown");
        assert_ne!(
            after["sign_in"]["checked_at"],
            before["sign_in"]["checked_at"]
        );
        assert!(after["limits"].is_null());
        unchanged(&mut fx, &after);
    }
}

#[test]
fn a_codex_login_without_an_identity_drops_the_former_reading() {
    let mut fx = Fixture::new();
    let home = fx.dir("codex-home");
    fx.fake_codex(|ctx, args| {
        if args == ["login"] {
            ctx.exit(0);
            return;
        }
        assert_eq!(args, ["app-server"]);
        match codex_request(&ctx)["method"].as_str().unwrap() {
            "account/read" => codex_reply(
                &ctx,
                json!({
                    "account":{"type":"chatgpt","planType":"plus"}, "requiresOpenaiAuth":true
                }),
            ),
            "account/rateLimits/read" => codex_reply(
                &ctx,
                json!({"rateLimits":{
                    "limitId":"codex",
                    "primary":{"usedPercent":17,"windowDurationMins":300,"resetsAt":4102444800_i64}
                }}),
            ),
            other => panic!("Unexpected Codex request {other}"),
        }
    });
    let account = fx.register("codex", &home);
    let id = account_id(&account);
    let args = json!({"account_id":id});
    let reading = ok(fx.read("account.read_limits", args.clone()))["reading"].clone();
    assert_eq!(reading["source"], "codex_app_server");
    next_check(&account);
    let before = checked(&mut fx, &account);
    assert_eq!(before["sign_in"]["state"], "signed_in");
    assert!(before["sign_in"]["identity"].is_null());
    assert_eq!(before["limits"], reading);
    next_check(&before);
    let (mut events, _) = fx.watch(&["accounts"]);
    ok(fx.write("account.sign_in", args));
    let event = statusline_event(&fx, &mut *events, id);
    let after = listed(&mut fx, &before);
    assert_eq!(after["sign_in"], event["sign_in"]);
    assert_eq!(after["sign_in"]["state"], "signed_in");
    assert_eq!(after["sign_in"]["method"], "chatgpt");
    assert!(after["sign_in"]["identity"].is_null());
    assert_ne!(
        after["sign_in"]["checked_at"],
        before["sign_in"]["checked_at"]
    );
    assert!(
        event["limits"].is_null(),
        "the identity-free login left the former reading"
    );
    home_moves::wait_until(|| listed(&mut fx, &before)["limits"]["read_at"].is_string());
    let updated = statusline_event(&fx, &mut *events, id);
    let renewed = &updated["limits"];
    assert_eq!(updated["sign_in"], event["sign_in"]);
    assert_eq!(renewed["source"], "codex_app_server");
    assert_ne!(renewed["read_at"], reading["read_at"]);
    assert_eq!(listed(&mut fx, &before)["limits"], *renewed);
}

#[test]
fn first_failed_checks_record_unknown_once_for_both_clients() {
    for (client, path) in [
        ("codex", "codex-home"),
        ("antigravity", ".gemini/antigravity-cli"),
    ] {
        let mut fx = Fixture::new();
        fx.fake_codex(|ctx, _| ctx.exit(1));
        agy_answering(&fx, "agy 1.5.28", &agy_answer(1, AGY_USAGE_OTHER_ERROR));
        let home = fx.dir(path);
        let first = fx.register(client, &home);
        assert_eq!(first["sign_in"]["state"], "unknown");
        assert!(first["sign_in"]["checked_at"].is_string());
        assert!(first["limits"].is_null());
        next_check(&first);
        unchanged(&mut fx, &first);
    }
}

fn agy_with_reading() -> (Fixture, Value, AgyAnswer) {
    let mut fx = Fixture::new();
    let home = fx.dir(".gemini/antigravity-cli");
    let answer = agy_answer(0, AGY_USAGE_RECORDED);
    agy_answering(&fx, "agy 1.5.28", &answer);
    let before = fx.register("antigravity", &home);
    assert_eq!(before["sign_in"]["state"], "signed_in");
    assert_eq!(before["limits"]["source"], "agy_usage");
    assert_eq!(before["limits"]["windows"][0]["used_percent"], 99.3);
    next_check(&before);
    (fx, before, answer)
}

#[test]
fn agy_keeps_both_times_after_each_failure_and_replaces_both_on_success() {
    for (code, body) in [
        (1, AGY_USAGE_OTHER_ERROR),
        (1, AGY_USAGE_RECORDED),
        (2, "not json"),
        (1, ""),
    ] {
        let (mut fx, before, answer) = agy_with_reading();
        *answer.lock().unwrap() = (code, body.to_owned());
        unchanged(&mut fx, &before);
        *answer.lock().unwrap() = (0, AGY_USAGE_RECORDED.replace("0.007009710650891066", "0.5"));
        let renewed = checked(&mut fx, &before);
        assert_eq!(renewed["sign_in"]["state"], "signed_in");
        assert_ne!(
            renewed["sign_in"]["checked_at"],
            before["sign_in"]["checked_at"]
        );
        assert_ne!(renewed["limits"]["read_at"], before["limits"]["read_at"]);
        assert_eq!(renewed["limits"]["windows"][0]["used_percent"], 50.0);
        let row = listed(&mut fx, &before);
        assert_eq!(row["sign_in"], renewed["sign_in"]);
        assert_eq!(row["limits"], renewed["limits"]);
    }
}

#[test]
fn agy_keeps_the_reading_through_repeated_failures_until_authentication_is_required() {
    let (mut fx, before, answer) = agy_with_reading();
    for (code, body) in [
        (0, AGY_USAGE_OTHER_ERROR),
        (2, AGY_USAGE_AUTH_REQUIRED),
        (1, "authentication required"),
        (
            0,
            "{\"status\":\"SUCCESS\",\"error\":\"authentication required\"}",
        ),
        (0, "{\"status\":\"SUCCESS\",\"num_turns\":1}"),
    ] {
        *answer.lock().unwrap() = (code, body.to_owned());
        unchanged(&mut fx, &before);
    }
    *answer.lock().unwrap() = (1, AGY_USAGE_AUTH_REQUIRED.to_owned());
    let ended = checked(&mut fx, &before);
    assert_eq!(ended["sign_in"]["state"], "unknown");
    assert_ne!(
        ended["sign_in"]["checked_at"],
        before["sign_in"]["checked_at"]
    );
    assert!(ended["limits"].is_null());
    let row = listed(&mut fx, &before);
    assert_eq!(row["sign_in"], ended["sign_in"]);
    assert!(row["limits"].is_null());
}

#[test]
fn agy_keeps_the_reading_when_old_cut_off_or_missing() {
    let (mut fx, before, answer) = agy_with_reading();
    agy_answering(&fx, "agy 1.5.21", &answer);
    unchanged(&mut fx, &before);
    fx.fake_agy("agy 1.5.28", |ctx, _| {
        ctx.write_out(b"{\"status\":\"SUCCESS\",").unwrap();
        ctx.exit(1);
    });
    unchanged(&mut fx, &before);
    fx.machine.move_program(
        fx._root.path().join("bin/agy"),
        fx._root.path().join("away"),
    );
    unchanged(&mut fx, &before);
}

#[test]
fn failed_agy_reads_wait_for_the_next_interval() {
    let mut fx = Fixture::new();
    fs::write(
        fx.core.client.paths.dirs().config.join("config.toml"),
        "reading_min_interval_ms = 2000\n",
    )
    .unwrap();
    fx.restart();
    let home = fx.dir(".gemini/antigravity-cli");
    let answer = agy_answer(0, AGY_USAGE_RECORDED);
    let runs = agy_answering(&fx, "agy 1.5.28", &answer);
    let before = fx.register("antigravity", &home);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(before["limits"]["source"], "agy_usage");
    *answer.lock().unwrap() = (1, AGY_USAGE_OTHER_ERROR.to_owned());
    let mut read = || {
        let result = ok(fx.read("account.read_limits", json!({"account_id":before["id"]})));
        assert_eq!(result["reading"], before["limits"]);
    };
    let registered = Instant::now();
    home_moves::wait_until(|| registered.elapsed() >= Duration::from_secs(2));
    read();
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    let failed = Instant::now();
    read();
    assert_eq!(
        runs.load(Ordering::SeqCst),
        2,
        "a second read ran agy inside the interval"
    );
    home_moves::wait_until(|| failed.elapsed() >= Duration::from_secs(2));
    read();
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    unchanged(&mut fx, &before);
    assert_eq!(runs.load(Ordering::SeqCst), 4);
    let _ = ok(fx.read("account.read_limits", json!({"account_id":before["id"]})));
    assert_eq!(
        runs.load(Ordering::SeqCst),
        4,
        "the failed sign-in check also counts"
    );
}
