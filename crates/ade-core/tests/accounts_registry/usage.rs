//! The `usage` feature through the real core and the vendor doubles (ADE-129, usage.md 5.1,
//! 5.2 and the readings of 2.2).
//!
//! Driven through the real readers: the Codex app-server double, the Claude status-line
//! reports and the fake `agy`. Seeded instead, in `src/usage/limits/tests.rs`: Qwen Code's
//! quota error, which has its own double in `qwen_adapter.rs` that this fixture lacks.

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
