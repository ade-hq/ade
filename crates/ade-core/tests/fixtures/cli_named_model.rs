//! `ade role start --model` in a project with an account plan, from a lead's own tab.
use super::writes::{answer, prepare, send, start_core, start_owner};
use super::*;

/// A second connection of the owner that knows the account plan.
fn plan_owner(core: &Core<'_>) -> Owner {
    let runtime = runtime();
    let stream = runtime
        .block_on(core.root.platform.ipc.connect(BOUND))
        .unwrap()
        .stream;
    let mut owner = Owner {
        stream,
        runtime,
        id: 0,
    };
    owner.send(&json!({"t":"hello","protocol":{"versions":[1]},
                      "client":{"name":"ade-test","version":"1"},
                      "features":["agents","accounts","usage","control","tasks","account_plan","pick"],
                      "auth":{"scheme":"peer"}}));
    assert_eq!(owner.receive()["t"], "welcome");
    owner
}

/// Event: a lead starts a worker with `ade` on a pair of its own, then on a model for which the
/// plan has no account, and then on the short name of a family with a paused model.
#[test]
fn role_start_runs_on_the_named_model_or_says_why_not() {
    if !waiting::in_delegated_scope(
        "named_model::role_start_runs_on_the_named_model_or_says_why_not",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "lead", "lead");
    owner.call(
        "account.update",
        json!({"account_id":account,"overage":"none"}),
        None,
    );
    let db =
        rusqlite::Connection::open(root.platform.paths.dirs().state.join("ade.sqlite3")).unwrap();
    db.busy_timeout(BOUND).unwrap();
    let now = chrono::Utc::now();
    let resets_at = (now + chrono::TimeDelta::hours(1)).to_rfc3339();
    let reading = json!({"source":"claude_statusline","read_at":now.to_rfc3339(),"verdict":"room",
        "windows":[{"name":"five_hour","used_percent":10,"reached":false,"window_minutes":300,
            "resets_at":resets_at}]});
    db.execute(
        "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![account, reading.to_string(), now.timestamp_millis()],
    )
    .unwrap();
    let mut planner = plan_owner(&core);
    let saved = planner.call("account.plan.get", json!({"project_id":project}), None);
    planner.call(
        "account.plan.set",
        json!({"project_id":project,"revision":saved["revision"],"plan":{"auto_move":false,
            "allowed":[{"account_id":account,"client":"claude_code","spend_cap":null,
                "limit_share_percent":null,"five_hour_share_percent":null}],"overflow":[]}}),
        None,
    );

    let start = |key: &str, client: &str, model: &str, status: i32| -> Value {
        let brief = brief.to_str().unwrap();
        send(
            &root,
            "lead",
            &[
                "role", "start", key, "--main", "--client", client, "--model", model, "--effort",
                "medium", "--brief", brief, "--json",
            ],
        );
        let reply = answer(&root, "lead");
        assert_eq!(reply["status"], status, "{reply}");
        let output = if status == 0 { "stdout" } else { "stderr" };
        serde_json::from_str(reply[output].as_str().unwrap().lines().last().unwrap()).unwrap()
    };
    let started = start("worker", "claude_code", "claude-opus-5-5", 0);
    assert_eq!(started["role"]["model"], "claude-opus-5-5", "{started}");
    assert_eq!(started["role"]["effort"], "medium", "{started}");
    let refused = start("other", "codex", "gpt-6.2-sol", 1);
    assert_eq!(refused["code"], "no_account", "{refused}");
    let candidates = refused["details"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1, "{refused}");
    assert_eq!(candidates[0]["model"], "gpt-6.2-sol", "{refused}");
    assert_eq!(candidates[0]["reasons"], json!(["no_account_in_plan"]));

    let mut pause = |models: Value| {
        let saved = planner.call("pick.policy.get", json!({}), None);
        let mut policy = saved["policy"].clone();
        policy["paused_models"] = models;
        let args = json!({"policy":policy, "expected_revision":saved["revision"]});
        planner.call("pick.policy.replace", args, Some(Uuid::now_v7()));
    };
    pause(json!([{"client":"claude_code", "model":"claude-opus-5-5",
        "since":"2026-12-01T00:00:00Z", "reason_code":"operator_hold"}]));
    let refused = start("short", "claude_code", "opus", 1);
    assert_eq!(refused["code"], "no_account", "{refused}");
    let candidates = refused["details"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1, "{refused}");
    assert_eq!(candidates[0]["model"], "opus", "{refused}");
    assert_eq!(candidates[0]["reasons"], json!(["model_paused"]));
    pause(json!([]));
    let started = start("short", "claude_code", "opus", 0);
    assert_eq!(started["role"]["model"], "opus", "{started}");
}
