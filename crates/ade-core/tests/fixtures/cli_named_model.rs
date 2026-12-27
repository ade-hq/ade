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
                      "features":["agents","accounts","usage","control","tasks","account_plan",
                                  "account_plan_all","pick"],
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

/// Event: a lead starts workers with `ade` and names a client only when it wants that one. The plan
/// has a Claude account and none of Codex.
#[test]
fn role_start_holds_the_named_client_and_leaves_the_rest_to_the_plan() {
    if !waiting::in_delegated_scope(
        "named_model::role_start_holds_the_named_client_and_leaves_the_rest_to_the_plan",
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
    let resets_at = (chrono::Utc::now() + chrono::TimeDelta::hours(1)).to_rfc3339();
    let used = |percent: u8| {
        let now = chrono::Utc::now();
        let full = percent == 100;
        let reading = json!({"source":"claude_statusline","read_at":now.to_rfc3339(),
            "verdict":if full { "full" } else { "room" },
            "windows":[{"name":"five_hour","used_percent":percent,"reached":full,
                "window_minutes":300,"resets_at":resets_at}]});
        db.execute(
            "INSERT OR REPLACE INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![account, reading.to_string(), now.timestamp_millis()],
        )
        .unwrap();
    };
    let start = |key: &str, flags: &[&str]| -> Value {
        let brief = brief.to_str().unwrap();
        let mut words = vec!["role", "start", key, "--main", "--brief", brief];
        words.extend(flags);
        send(&root, "lead", &words);
        answer(&root, "lead")
    };
    let said = |reply: &Value, output: &str| -> Value {
        serde_json::from_str(reply[output].as_str().unwrap().lines().last().unwrap()).unwrap()
    };

    // Without a plan nothing else gives the client.
    let reply = start("worker", &["--json"]);
    assert_eq!(reply["status"], 1, "{reply}");
    let refused = said(&reply, "stderr");
    assert_eq!(refused["code"], "invalid_argument", "{refused}");
    assert_eq!(refused["details"]["reason"], "client_required", "{refused}");

    let mut planner = plan_owner(&core);
    let saved = planner.call("account.plan.get", json!({"project_id":project}), None);
    planner.call(
        "account.plan.set",
        json!({"project_id":project,"revision":saved["revision"],"plan":{"auto_move":false,
            "allowed":[{"account_id":account,"client":"claude_code","spend_cap":null,
                "limit_share_percent":null,"five_hour_share_percent":null}],"overflow":[]}}),
        None,
    );
    used(10);

    // The plan could run it on Claude, and the caller chose Codex.
    let reply = start("codex", &["--client", "codex", "--json"]);
    assert_eq!(reply["status"], 1, "{reply}");
    let refused = said(&reply, "stderr");
    assert_eq!(refused["code"], "no_account", "{refused}");
    let details = &refused["details"];
    assert_eq!(details["client"], "codex", "{refused}");
    assert_eq!(details["reason"], "no_account_in_plan", "{refused}");
    let candidates = details["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1, "{refused}");
    assert_eq!(candidates[0]["client"], "codex", "{refused}");

    for (key, flags) in [
        ("any", &["--json"][..]),
        ("claude", &["--client", "claude_code", "--json"][..]),
    ] {
        let reply = start(key, flags);
        assert_eq!(reply["status"], 0, "{reply}");
        let started = said(&reply, "stdout");
        assert_eq!(started["role"]["client"], "claude_code", "{started}");
    }

    // A person who reads the plain answer sees the client and the time.
    used(100);
    let reply = start("later", &["--client", "claude_code"]);
    assert_eq!(reply["status"], 1, "{reply}");
    let words = reply["stderr"].as_str().unwrap();
    assert!(
        words.contains("no eligible launch on Claude Code"),
        "{words}"
    );
    assert!(words.contains("retry_at: "), "{words}");
}

/// Event: a lead starts a worker with `ade` in a project on all accounts, and the only one can charge
/// extra. What `ade` prints says who can start there, and what naming it comes to.
#[test]
fn role_start_says_who_can_start_on_the_account_left_to_a_name() {
    if !waiting::in_delegated_scope(
        "named_model::role_start_says_who_can_start_on_the_account_left_to_a_name",
    ) {
        return;
    }
    let root = Root::new();
    let core = start_core(&root, None);
    let mut owner = core.owner();
    let (_, project, account, brief) = prepare(&root, &mut owner);
    start_owner(&mut owner, &project, &account, "lead", "lead");
    owner.call(
        "control.overage.set",
        json!({"project_id":project,"account_id":account,"allowed":false}),
        None,
    );
    owner.call(
        "account.update",
        json!({"account_id":account,"overage":"possible"}),
        None,
    );
    let mut planner = plan_owner(&core);
    let saved = planner.call("account.plan.get", json!({"project_id":project}), None);
    planner.call(
        "account.plan.set",
        json!({"project_id":project,"revision":saved["revision"],"plan":{"accounts":"all",
            "auto_move":false,"allowed":[],"overflow":[]}}),
        None,
    );

    let brief = brief.to_str().unwrap();
    let words = ["role", "start", "worker", "--main", "--brief", brief];
    send(&root, "lead", &words);
    let reply = answer(&root, "lead");
    assert_eq!(reply["status"], 1, "{reply}");
    let printed = reply["stderr"].as_str().unwrap();
    // The operation's id stands on a line of its own before it.
    let refusal = (printed.lines())
        .find(|line| line.starts_with("ade: no_account: "))
        .unwrap_or_else(|| panic!("no refusal in {printed}"));
    assert!(
        refusal.contains(
            "A person can start an agent on \"Fixture\". If you name this account yourself, \
             adehq asks the person first."
        ),
        "{printed}"
    );
}
