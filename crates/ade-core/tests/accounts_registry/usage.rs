//! The `usage` feature through the real core and the vendor doubles (ADE-129, usage.md 5.1,
//! 5.2 and the readings of 2.2).
//!
//! Driven through the real readers: the Codex app-server double, the Claude status-line
//! reports and the fake `agy`. Qwen Code's quota error is driven through its own double in
//! `tests/fixtures/qwen/usage_view.rs`, which needs that harness.

use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

const WELCOME_ALL: [&str; 3] = ["accounts", "agents", "usage"];

fn connect_with(fx: &Fixture, features: &[&str]) -> (Box<dyn IpcStream>, Vec<String>) {
    let mut connection = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(features);
    fx.core.write(&mut *connection, &greeting);
    let welcome = fx.core.read(&mut *connection);
    assert_eq!(welcome["t"], "welcome", "{welcome}");
    let mut granted: Vec<String> = welcome["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| feature.as_str().unwrap().to_owned())
        .collect();
    granted.sort();
    (connection, granted)
}

fn limits_of(fx: &Fixture, connection: &mut dyn IpcStream, id: &str) -> Value {
    let result = ok(fx.core.request(connection, 20, "usage.limits", json!({})));
    result["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["account_id"] == id)
        .unwrap_or_else(|| panic!("no account {id} in {result}"))
        .clone()
}

#[test]
fn the_usage_ops_and_topic_exist_only_with_the_feature_and_it_needs_accounts_and_agents() {
    let fx = Fixture::new();
    let args = [
        ("usage.limits", json!({})),
        ("usage.spend", json!({"period":"24h","by":"project"})),
        ("usage.models", json!({"period":"24h"})),
    ];
    // Without the feature the operations do not exist and the topic is refused at its index.
    let mut plain = fx.core.connect();
    assert_eq!(fx.core.greet(&mut *plain)["features"], json!([]));
    for (index, (op, args)) in args.iter().enumerate() {
        refusal(
            fx.core
                .request(&mut *plain, 2 + index as u32, op, args.clone()),
            "unknown_op",
        );
    }
    let refused = refusal(
        fx.core.request(
            &mut *plain,
            9,
            "events.subscribe",
            json!({"topics":["operations","usage"]}),
        ),
        "invalid_argument",
    );
    assert_eq!(refused["pointer"], "/args/topics/1");

    // `usage` is enabled only beside `accounts` and `agents`.
    for (asked, granted) in [
        (vec!["usage"], vec![]),
        (vec!["accounts", "usage"], vec!["accounts"]),
        (vec!["agents", "usage"], vec!["agents"]),
        (WELCOME_ALL.to_vec(), WELCOME_ALL.to_vec()),
    ] {
        let (mut connection, features) = connect_with(&fx, &asked);
        assert_eq!(features, granted, "asked for {asked:?}");
        if !features.contains(&"usage".to_owned()) {
            refusal(
                fx.core
                    .request(&mut *connection, 2, "usage.limits", json!({})),
                "unknown_op",
            );
        }
    }

    // A snapshot of `["accounts", "usage"]` gets `accounts` and no key for `usage`.
    let (mut full, _) = connect_with(&fx, &WELCOME_ALL);
    let subscribed = ok(fx.core.request(
        &mut *full,
        3,
        "events.subscribe",
        json!({"topics":["accounts","usage"],"snapshot":true}),
    ));
    assert!(
        subscribed["snapshot"].get("accounts").is_some(),
        "{subscribed}"
    );
    assert!(
        subscribed["snapshot"].get("usage").is_none(),
        "{subscribed}"
    );
}

#[test]
fn an_id_never_stored_is_not_found() {
    let fx = Fixture::new();
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    let missing = Uuid::now_v7();
    for (op, args) in [
        ("usage.limits", json!({"project_id": missing})),
        (
            "usage.spend",
            json!({"period":"7d","by":"account","filter":{"account_id": missing}}),
        ),
        (
            "usage.spend",
            json!({"period":"7d","by":"role","filter":{"role_id": missing}}),
        ),
        (
            "usage.models",
            json!({"period":"30d","filter":{"project_id": missing}}),
        ),
    ] {
        refusal(fx.core.request(&mut *connection, 5, op, args), "not_found");
    }
}

#[test]
fn a_failed_codex_read_and_a_reply_of_thirty_three_windows_each_give_empty() {
    let mut fx = Fixture::new();
    let failing_home = fx.dir("codex-failing");
    let wide_home = fx.dir("codex-33");
    let working_home = fx.dir("codex-working");
    let failing = fx.register("codex", &failing_home);
    let wide = fx.register("codex", &wide_home);
    let working = fx.register("codex", &working_home);
    let failing_path = fx.core.client.paths.canonicalize(&failing_home).unwrap();
    let wide_path = fx.core.client.paths.canonicalize(&wide_home).unwrap();
    fx.fake_codex(move |ctx, _| {
        let selected = ctx
            .environment()
            .get(OsStr::new("CODEX_HOME"))
            .map(PathBuf::from);
        let window = json!({"usedPercent":10,"windowDurationMins":300,"resetsAt":4102444800_i64});
        let result = if selected.as_deref() == Some(failing_path.as_path()) {
            json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":"unreadable"}}})
        } else if selected.as_deref() == Some(wide_path.as_path()) {
            let buckets: serde_json::Map<String, Value> = (0..33)
                .map(|index| {
                    let id = format!("limit-{index:02}");
                    (id.clone(), json!({"limitId":id,"primary":window}))
                })
                .collect();
            json!({"rateLimits":{"limitId":"codex","primary":window},"rateLimitsByLimitId":buckets})
        } else {
            json!({"rateLimits":{"limitId":"codex","primary":window}})
        };
        codex_request(&ctx);
        codex_reply(&ctx, result);
    });
    for account in [&failing, &wide, &working] {
        ok(fx.read("account.read_limits", json!({"account_id":account["id"]})));
    }
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    for account in [&failing, &wide] {
        let view = limits_of(&fx, &mut *connection, account_id(account));
        assert_eq!(view["reading"]["state"], "empty", "{view}");
        assert_eq!(view["reading"]["source"], "codex_app_server", "{view}");
    }
    let view = limits_of(&fx, &mut *connection, account_id(&working));
    assert_eq!(view["reading"]["state"], "fresh", "{view}");
    assert_eq!(view["reading"]["completeness"], "complete");
    assert_eq!(view["reading"]["windows"][0]["class"], "five_hour");
}

#[test]
fn idle_claude_reports_control_fallback_and_unavailable_reasons() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let mut fx = Fixture::start("", true);
    let control_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let version_calls = Arc::new(AtomicUsize::new(0));
    let control = Arc::clone(&control_calls);
    let fallback = Arc::clone(&fallback_calls);
    let versions = Arc::clone(&version_calls);
    fx.machine.register_program(
        fx._root.path().join("bin/claude"),
        Arc::new(move |ctx, args| {
            let config = Path::new(ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
            let name = config.file_name().and_then(OsStr::to_str).unwrap();
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            match args.as_slice() {
                ["--version"] => {
                    versions.fetch_add(1, Ordering::SeqCst);
                    let version = match name {
                        "older" => "2.1.317",
                        "control" | "partial" => "2.1.318",
                        "baseline" => "2.1.341",
                        _ => "2.1.346",
                    };
                    ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                        .unwrap();
                }
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let plan = if name == "team" { "team" } else { "pro" };
                    ctx.write_out(
                        json!({"configDirectory":config,"authMethod":"claude.ai","subscriptionType":plan})
                            .to_string()
                            .as_bytes(),
                    )
                    .unwrap();
                }
                [.., "--input-format", "stream-json"] => {
                    let request = codex_line(&ctx, &mut Vec::new());
                    assert_eq!(request["type"], "control_request");
                    assert_eq!(request["request_id"], "ade-usage");
                    assert_eq!(request["request"], json!({"subtype":"get_usage","skip_behaviors":true}));
                    assert!(!matches!(name, "team" | "older"));
                    control.fetch_add(1, Ordering::SeqCst);
                    match name {
                        "control" => ctx
                            .write_out(include_bytes!("../fixtures/claude/get-usage.jsonl"))
                            .unwrap(),
                        "partial" => ctx
                            .write_out(include_bytes!("../fixtures/claude/get-usage-partial.jsonl"))
                            .unwrap(),
                        "model-call" => {
                            ctx.write_out(include_bytes!("../fixtures/claude/get-usage.jsonl"))
                                .unwrap();
                            ctx.write_out(b"{\"type\":\"assistant\",\"message\":{\"model\":\"fixture-model\"}}\n")
                                .unwrap();
                        }
                        _ => ctx.write_out(b"unrecognised control response\n").unwrap(),
                    }
                }
                [.., "/usage"] => {
                    assert!(matches!(name, "baseline" | "newer" | "unrecognised"));
                    fallback.fetch_add(1, Ordering::SeqCst);
                    let capture = include_str!("../fixtures/claude/idle-usage.jsonl");
                    let capture = if name == "unrecognised" {
                        capture.replace("\"weekly_scoped\"", "\"unknown_window\"")
                    } else {
                        capture.to_owned()
                    };
                    ctx.write_out(capture.as_bytes()).unwrap();
                }
                _ => panic!("unexpected Claude arguments: {args:?}"),
            }
        }),
    );
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    let mut blocked_id = None;
    for (name, expected) in [
        ("control", Ok("claude_usage_control")),
        ("partial", Ok("claude_usage_control")),
        ("baseline", Ok("claude_usage_command")),
        ("newer", Ok("claude_usage_command")),
        ("older", Err("claude_version_unsupported")),
        ("team", Err("claude_plan_unsupported")),
        ("unrecognised", Err("claude_output_unrecognised")),
        ("model-call", Err("claude_model_call")),
    ] {
        let home = fx.dir(name);
        let account = fx.register("claude_code", &home);
        let id = account_id(&account);
        let result = ok(fx.read("account.read_limits", json!({"account_id":id})));
        let view = limits_of(&fx, &mut *connection, id);
        match expected {
            Ok(source) => {
                assert_eq!(result["reading"]["source"], source, "{name}");
                assert_eq!(view["reading"]["source"], source, "{name}");
                if name == "partial" {
                    assert_eq!(result["reading"]["verdict"], "unknown");
                    assert_eq!(view["reading"]["completeness"], "incomplete");
                    assert!(view["reading"]["windows"][0]["used_percent"].is_null());
                    assert_eq!(view["reading"]["windows"][0]["name"], "five_hour");
                    assert_eq!(view["reading"]["windows"][1]["used_percent"], 100);
                    assert_eq!(view["reading"]["windows"][1]["reached"], true);
                } else {
                    assert_eq!(view["reading"]["windows"][0]["used_percent"], 25, "{name}");
                }
                assert_eq!(
                    view["reading"]["windows"][2]["name"], "seven_day_scoped.1",
                    "{name}"
                );
            }
            Err(why) => {
                assert!(result["reading"].is_null(), "{name}: {result}");
                assert_eq!(view["reading"], json!({"state":"none","why":why}), "{name}");
                let versions = version_calls.load(Ordering::SeqCst);
                let replay = ok(fx.read("account.read_limits", json!({"account_id":id})));
                assert_eq!(replay, result, "{name}");
                assert_eq!(
                    limits_of(&fx, &mut *connection, id)["reading"],
                    view["reading"],
                    "{name}"
                );
                assert_eq!(version_calls.load(Ordering::SeqCst), versions, "{name}");
            }
        }
        if name == "model-call" {
            blocked_id = Some(id.to_owned());
        }
    }
    assert_eq!(control_calls.load(Ordering::SeqCst), 6);
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 3);

    drop(connection);
    fx.restart();
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    let id = blocked_id.unwrap();
    assert_eq!(
        limits_of(&fx, &mut *connection, &id)["reading"]["why"],
        "claude_model_call"
    );
    let result = ok(fx.read("account.read_limits", json!({"account_id":id})));
    assert!(result["reading"].is_null());
    assert_eq!(control_calls.load(Ordering::SeqCst), 6);
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 3);
}

#[test]
fn codex_and_antigravity_read_limits_without_any_terminal() {
    let mut fx = Fixture::new();
    let codex_home = fx.dir("idle-codex");
    let agy_home = fx.dir(".gemini/antigravity-cli");
    let codex = fx.register("codex", &codex_home);
    let agy = fx.register("antigravity", &agy_home);
    // Registration attempts a sign-in check before the agy double is installed.
    // Age that failure so account.read_limits can retry after its cooldown.
    assert_eq!(agy["sign_in"]["state"], "unknown");
    assert!(agy["sign_in"]["checked_at"].is_string());
    assert_eq!(
        fx.db()
            .execute(
                "UPDATE accounts SET sign_in = json_set(sign_in, '$.checked_at', ?1) WHERE id = ?2",
                params!["2000-01-01T00:00:00.000Z", account_id(&agy)],
            )
            .unwrap(),
        1
    );
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        assert_eq!(codex_request(&ctx)["method"], "account/rateLimits/read");
        codex_reply(
            &ctx,
            json!({
                "rateLimits": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 17, "windowDurationMins": 300, "resetsAt": 4102444800_i64},
                    "secondary": {"usedPercent": 32, "windowDurationMins": 10080, "resetsAt": 4102444800_i64}
                }
            }),
        );
    });
    let runs = agy_answering(&fx, "agy 1.5.28", &agy_answer(0, AGY_USAGE_RECORDED));
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    for (id, record, source) in [(2, &codex, "codex_app_server"), (3, &agy, "agy_usage")] {
        let read = ok(fx.core.request(
            &mut *connection,
            id,
            "account.read_limits",
            json!({"account_id": record["id"]}),
        ));
        let reading = &limits_of(&fx, &mut *connection, account_id(record))["reading"];
        assert_eq!(reading["state"], "fresh", "{reading}");
        assert_eq!(reading["source"], source);
        assert_eq!(reading["read_at"], read["reading"]["read_at"]);
        assert!(reading["read_at"].as_str().is_some());
        assert!(reading["windows"].as_array().unwrap().len() >= 2);
    }
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(fx.launches.lock().unwrap().is_empty());
}

#[test]
fn qwen_console_month_and_reasons_follow_the_window_without_updating_cli_limits() {
    let mut fx = Fixture::new();
    let home = fx.dir("qwen-console-home");
    let qwen = fx.register("qwen_code", &home);
    let account_id = account_id(&qwen);
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    let initial = limits_of(&fx, &mut *connection, account_id);
    assert_eq!(initial["reading"]["why"], "qwen_console_closed");

    let read_at_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let earlier_read = read_at_ms - 65 * 60_000;
    let month = json!({
        "state": "month", "used_percent": 42.5,
        "read_at_ms": earlier_read, "resets_at_ms": read_at_ms + 86_400_000,
    });
    for (index, (report, why)) in [
        (month, None),
        (json!({"state":"sign_in"}), Some("qwen_console_sign_in")),
        (json!({"state":"closed"}), Some("qwen_console_closed")),
    ]
    .into_iter()
    .enumerate()
    {
        ok(fx.core.request(
            &mut *connection,
            index as u32 + 2,
            "account.qwen_console_report",
            json!({"account_id": account_id, "report": report}),
        ));
        let view = limits_of(&fx, &mut *connection, account_id);
        let reading = &view["reading"];
        if let Some(why) = why {
            assert_eq!(reading["why"], why, "{reading}");
        } else {
            assert_eq!(reading["state"], "fresh", "{reading}");
            assert_eq!(reading["source"], "qwen_console", "{reading}");
            assert_eq!(reading["windows"][0]["name"], "month");
            assert_eq!(reading["windows"][0]["used_percent"], 42.5);
            assert!(reading["read_at"].is_string());
        }
        assert!(
            ok(fx.read("account.read_limits", json!({"account_id": account_id})))["reading"]
                .is_null()
        );
    }
}

#[test]
fn claude_status_lines_with_dropped_windows_give_empty_incomplete_and_unknown() {
    let mut fx = Fixture::new();
    let cwd = fx.dir("usage-statusline-work");
    let home = fx.dir("usage-statusline-account");
    let registered = fx.register("claude_code", &home);
    let id = account_id(&registered);
    let (_, role) = project_and_role(&fx.db());
    let mut session = StatuslineSession::new(&mut fx, &cwd, &home, id, &role);
    let mut adapter = connect_statusline(&fx);
    session.confirm(&fx, &mut *adapter);
    let (mut events, _) = fx.watch(&["accounts"]);
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);

    let mut duration = 20;
    let mut report = |fx: &Fixture, rate_limits: Value| {
        session.payload["cost"]["total_api_duration_ms"] = json!(duration);
        duration += 1;
        session.payload["rate_limits"] = rate_limits;
        session.report(fx, &mut *adapter);
        statusline_event(fx, &mut *events, id);
    };

    // No window object in `rate_limits`: nothing is kept.
    report(&fx, json!({"five_hour":"invalid"}));
    let view = limits_of(&fx, &mut *connection, id);
    assert_eq!(view["reading"]["state"], "empty", "{view}");
    assert_eq!(view["reading"]["source"], "claude_statusline");

    // A window dropped beside a readable one: the reader says `unknown`, every kept window has
    // a percent, so some window was left out.
    report(
        &fx,
        json!({"five_hour":{"used_percentage":20},"seven_day":"invalid"}),
    );
    let view = limits_of(&fx, &mut *connection, id);
    assert_eq!(view["reading"]["state"], "fresh", "{view}");
    assert_eq!(view["reading"]["completeness"], "incomplete", "{view}");

    // With a reached window the reader says `full` before it looks at completeness.
    report(
        &fx,
        json!({"five_hour":{"used_percentage":100},"seven_day":"invalid"}),
    );
    let view = limits_of(&fx, &mut *connection, id);
    assert_eq!(view["reading"]["completeness"], "unknown", "{view}");
    assert_eq!(view["reading"]["headline"], "five_hour");
}

#[test]
fn a_failed_agy_run_and_a_missing_client_each_give_agy_no_windows_with_checked_at() {
    let mut fx = Fixture::new();
    let home = fx.dir(".gemini/antigravity-cli");
    let answer = agy_answer(1, AGY_USAGE_OTHER_ERROR);
    let runs = agy_answering(&fx, "agy 1.5.28", &answer);
    let failed = fx.register("antigravity", &home);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(failed["sign_in"]["state"], "unknown");
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    let view = limits_of(&fx, &mut *connection, account_id(&failed));
    assert_eq!(view["reading"]["state"], "none", "{view}");
    assert_eq!(view["reading"]["why"], "agy_no_windows", "{view}");
    assert!(failed["sign_in"]["checked_at"].is_string(), "{failed}");
    assert_eq!(
        view["reading"]["checked_at"],
        failed["sign_in"]["checked_at"]
    );
    let id = account_id(&failed);
    let replay = ok(fx.read("account.read_limits", json!({"account_id":id})));
    assert!(replay["reading"].is_null());
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(
        limits_of(&fx, &mut *connection, id)["reading"],
        view["reading"]
    );

    let mut missing = Fixture::without_program("agy");
    let home = missing.dir(".gemini/antigravity-cli");
    let account = missing.register("antigravity", &home);
    assert_eq!(account["sign_in"]["state"], "unknown");
    let (mut connection, _) = connect_with(&missing, &WELCOME_ALL);
    let view = limits_of(&missing, &mut *connection, account_id(&account));
    assert_eq!(view["reading"]["why"], "agy_no_windows", "{view}");
    assert_eq!(
        view["reading"]["checked_at"], account["sign_in"]["checked_at"],
        "{view}"
    );
}

#[test]
fn a_result_above_the_frame_limit_is_response_too_large_and_never_a_shorter_list() {
    let fx = Fixture::new();
    let db = fx.db();
    db.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    let hour = {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        now.div_euclid(3_600_000) * 3_600_000 - 3_600_000
    };
    let name = "n".repeat(5_000);
    for index in 0..1_000 {
        let project = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
              common_dir_file_id, state, added_at, updated_at, removed_at)
             VALUES (?1, ?2, ?3, '/gone', '/gone', '1:1', '/gone/.git', '1:2', 'ok', 1, 1, 2)",
            params![project, format!("key-{index}"), name],
        )
        .unwrap();
        db.execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour,
              project_id, role_id, client, account_id, input_tokens, cache_read_tokens,
              cache_write_tokens, output_tokens, source)
             VALUES ('t', 1, ?1, 'm', ?2, ?3, 'r', 'claude_code', NULL, 1, 0, 0, 1, 'transcript')",
            params![format!("s{index}"), hour, project],
        )
        .unwrap();
    }
    let (mut connection, _) = connect_with(&fx, &WELCOME_ALL);
    let args = json!({"period":"24h","by":"project"});
    refusal(
        fx.core.request(&mut *connection, 7, "usage.spend", args),
        "response_too_large",
    );
    // A smaller request on the same data still answers, with the rows it was asked for.
    let small = ok(fx.core.request(
        &mut *connection,
        8,
        "usage.spend",
        json!({"period":"24h","by":"project","limit":2}),
    ));
    assert_eq!(small["rows"].as_array().unwrap().len(), 3);
    assert_eq!(small["rows"][2]["key"]["rows"], 998);
}

#[test]
fn models_preserves_legacy_bytes_and_reports_outcomes_only_with_tasks() {
    use ade_core::wire::{
        accounts::AccountClient,
        agents::AdapterTokens,
        common::Timestamp,
        envelope::Success,
        usage::{
            UsageCoverage, UsageCoverageClient, UsageCurrency, UsageEquivalent,
            UsageEquivalentState, UsageIntake, UsageKind, UsageKindSource, UsageModelKind,
            UsageModelMeasures, UsageOutcomes, UsageOutcomesReason, UsageOutcomesState,
            UsagePeriod, UsageRate,
        },
    };
    use chrono::{DateTime, SecondsFormat, Utc};

    // The result and row types before task outcomes were added.
    #[derive(serde::Serialize)]
    struct LegacyModelRow {
        client: AccountClient,
        model: Option<String>,
        #[serde(flatten)]
        measures: UsageModelMeasures,
        kinds: Vec<UsageModelKind>,
    }

    #[derive(serde::Serialize)]
    struct LegacyModelsResult {
        as_of: Timestamp,
        period: UsagePeriod,
        from: Timestamp,
        to: Timestamp,
        models: Vec<LegacyModelRow>,
        coverage: UsageCoverage,
        outcomes: UsageOutcomes,
        rates: Vec<UsageRate>,
    }

    const HOUR_MS: i64 = 3_600_000;
    const MODEL: &str = "fixture-unpriced";
    let fx = Fixture::new();
    let db = fx.db();
    db.execute_batch(
        "INSERT INTO projects (id, key, name, path, canonical_path, file_id, common_dir,
          common_dir_file_id, state, added_at, updated_at)
         VALUES ('project', 'project', 'Project', '/usage', '/usage', '1:1', '/usage/.git',
          '1:2', 'ok', 1, 1);
         INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
         VALUES ('role', 'project', 'dev', 'Development', 'claude_code', 'never_started', 1, 1);",
    )
    .unwrap();
    let hour = Utc::now().timestamp_millis().div_euclid(HOUR_MS) * HOUR_MS - HOUR_MS;
    db.execute(
        "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id,
          role_id, client, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
         VALUES ('terminal', 1, 'session', ?1, ?2, 'project', 'role', 'claude_code', 11, 3, 2, 5,
          'transcript')",
        params![MODEL, hour],
    )
    .unwrap();
    drop(db);

    let mut features = WELCOME_ALL.to_vec();
    features.push("tasks");
    let (mut negotiated, granted) = connect_with(&fx, &features);
    assert!(granted.iter().any(|feature| feature == "tasks"));
    let (mut legacy, _) = connect_with(&fx, &WELCOME_ALL);
    let args = json!({"period":"24h"});
    fx.core.write(
        &mut *legacy,
        &json!({"t":"req","id":2,"op":"usage.models","args":args.clone()}),
    );
    let reply =
        String::from_utf8(fx.core.read_bytes(&mut *legacy, Duration::from_secs(5))).unwrap();
    let frame: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(frame["ok"], true, "{reply}");
    let as_of = frame["result"]["as_of"].as_str().unwrap();
    let millis = DateTime::parse_from_rfc3339(as_of)
        .unwrap()
        .timestamp_millis();
    let to = (millis.div_euclid(HOUR_MS) + 1) * HOUR_MS;
    let timestamp = |ms| {
        DateTime::<Utc>::from_timestamp_millis(ms)
            .unwrap()
            .to_rfc3339_opts(SecondsFormat::Millis, true)
    };
    let measures = UsageModelMeasures {
        sessions: 1,
        usage_hours: 1,
        roles: 1,
        projects: 1,
        tokens: AdapterTokens {
            input_tokens: 11,
            cache_read_tokens: 3,
            cache_write_tokens: 2,
            output_tokens: 5,
            reasoning_tokens: None,
        },
        counted_tokens: 18,
        equivalent: UsageEquivalent {
            state: UsageEquivalentState::None,
            amount_micros: 0,
            currency: UsageCurrency::Usd,
            unpriced_tokens: 21,
            lower_bound: false,
        },
        rate_ids: Vec::new(),
    };
    let expected = LegacyModelsResult {
        as_of: as_of.to_owned(),
        period: UsagePeriod::Day,
        from: timestamp(to - 24 * HOUR_MS),
        to: timestamp(to),
        models: vec![LegacyModelRow {
            client: AccountClient::ClaudeCode,
            model: Some(MODEL.to_owned()),
            measures: measures.clone(),
            kinds: vec![UsageModelKind {
                kind: UsageKind {
                    source: UsageKindSource::RoleKey,
                    key: "dev".to_owned(),
                },
                measures,
            }],
        }],
        coverage: UsageCoverage {
            model_filter_ignored: false,
            clients: vec![UsageCoverageClient {
                client: AccountClient::ClaudeCode,
                intake: UsageIntake::Supported,
                launches: 0,
                with_usage: 0,
            }],
        },
        outcomes: UsageOutcomes {
            state: UsageOutcomesState::Unavailable,
            reason: UsageOutcomesReason::NoTaskJournal,
        },
        rates: Vec::new(),
    };
    // IPC serializes the result into an object before writing the success envelope.
    let expected = Success::new(
        2,
        frame["ev"].as_u64().unwrap(),
        serde_json::to_value(expected).unwrap(),
    );
    assert_eq!(reply, serde_json::to_string(&expected).unwrap());

    let with_tasks = ok(fx.core.request(&mut *negotiated, 2, "usage.models", args));
    assert_eq!(
        with_tasks["outcomes"],
        json!({"state":"available","closed":0,"mixed":0,"unattributed":0,
               "min_tasks":10,"min_coverage_percent":80})
    );
}
