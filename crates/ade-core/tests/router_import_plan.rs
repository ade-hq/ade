//! Exercise C1 and the native editor over the same local owner connection.
#[allow(dead_code)]
mod service_helpers;

use ade_core::{
    store::{Change, ProjectRecord, Store},
    wire::projects::{ProjectOrigin, ProjectState},
};
use ade_platform::fake::{FakeConfig, platform};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use std::fs;

const PROJECT: &str = "01a254bc-f780-7000-8000-5eed00000001";

#[test]
fn reduced_pin_requires_approval_and_preserves_native_plan_edits() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (platform, machine) = platform(FakeConfig::new(dir)).unwrap();
    let path = dir.join("project");
    let git = path.join(".git");
    for folder in [
        &git,
        &dir.join("one"),
        &dir.join("two"),
        &dir.join("reserve"),
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    {
        let paths = platform.paths.as_ref();
        let instance = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &instance).unwrap();
        let at = chrono::Utc::now().timestamp_millis();
        store
            .apply(&[Change::PutProject(&ProjectRecord {
                id: PROJECT.into(),
                key: "fixture".into(),
                name: "Fixture".into(),
                path: path.to_string_lossy().into_owned(),
                canonical_path: paths.canonicalize(&path).unwrap(),
                file_id: paths.file_id(&path).unwrap(),
                common_dir: paths.canonicalize(&git).unwrap(),
                common_dir_file_id: paths.file_id(&git).unwrap(),
                default_branch: None,
                state: ProjectState::Ok,
                origin: ProjectOrigin::Local,
                added_at: at,
                updated_at: at,
                removed_at: None,
            })])
            .unwrap();
    }
    let accounts = dir.join("accounts.json");
    let compact = dir.join("compact.json");
    fs::write(&compact, r#"{"sessions":[]}"#).unwrap();
    fs::write(
        &accounts,
        json!({
            "accounts":[
                {"id":"one","client":"codex","codexHome":dir.join("one"),"share":90},
                {"id":"two","client":"codex","codexHome":dir.join("two"),"reservePct":9.5},
                {"id":"reserve","client":"claude","configDir":dir.join("reserve")},
                {"id":"skip","client":"openai-api"}
            ],
            "projects":[{"root":path,"name":"Fixture","accounts":["two","skip","one"]}]
        })
        .to_string(),
    )
    .unwrap();

    let db_path = platform.paths.dirs().state.join("ade.sqlite3");
    let core = Core::start(platform, machine.another_instance());
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!([
        "agents",
        "accounts",
        "account_plan",
        "create_project",
        "control"
    ]);
    core.write(&mut *stream, &greeting);
    assert_eq!(core.read(&mut *stream)["t"], "welcome");
    core.wait_initialized(&mut *stream);
    let mut id = 1;
    let mut send = |op, args| {
        id += 1;
        core.request(&mut *stream, id, op, args)
    };
    let mut args = json!({
        "accounts_path":accounts,"compact_path":compact,
        "choices":{
            "holds_reviewed":true,
            "accounts":[
                {"kind":"subscription","overage":"none","make_default":true},
                {"kind":"subscription","overage":"none","ceiling":84},
                {"kind":"subscription","overage":"none"},{}
            ],
            "pins":[{"apply":true,"quotas":[
                {"source_id":"two","limit_share_percent":35,"five_hour_share_percent":12}
            ]}]
        }
    });
    let confirm = |reply: &Value| json!({"preview_id":reply["result"]["preview_id"]});
    let get = json!({"project_id":PROJECT});
    let blocked = send("account.import.preview", args.clone());
    assert_eq!(
        blocked["result"]["pins"][0]["issue"], "confirm_reduced_pin",
        "{blocked}"
    );
    assert_eq!(blocked["result"]["ready"], false);
    assert_eq!(
        send("account.import.confirm", confirm(&blocked))["ok"],
        false
    );
    assert_eq!(
        send("account.list", json!({}))["result"]["accounts"],
        json!([])
    );

    args["choices"]["pins"][0]["reduced"] = json!(true);
    let reviewed = send("account.import.preview", args.clone());
    assert_eq!(reviewed["result"]["ready"], true, "{reviewed}");
    let pin = &reviewed["result"]["pins"][0];
    assert_eq!(pin["reduced"], json!(["two", "one"]));
    assert_eq!(
        pin["omitted"],
        json!([{"source_id":"skip","reason":"unmapped"}])
    );
    let standing = pin["plan"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "standing")
        .unwrap();
    assert_eq!(standing["accounts"], json!([]));
    assert_eq!(standing["policy_clients"], json!(["claude_code"]));
    assert_eq!(pin["plan"]["managed"], false);
    assert_eq!(pin["plan"]["auto_move"], true);
    let implementation = pin["plan"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "implementation")
        .unwrap();
    assert_eq!(implementation["accounts"], json!(["two", "one"]));
    assert_eq!(
        send("account.import.confirm", confirm(&reviewed))["result"]["pins"],
        1
    );
    let accounts = send("account.list", json!({}));
    let account = |label: &str| {
        accounts["result"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["label"] == label)
            .unwrap()
    };
    assert_eq!(account("two")["limit_ceiling_percent"], 84);
    let first = send("account.plan.get", get.clone());
    assert_eq!(first["result"]["mode"], "managed", "{first}");
    let rows = &first["result"]["plan"]["allowed"];
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert_eq!(rows[0]["account_id"], account("two")["id"]);
    assert_eq!(rows[1]["account_id"], account("one")["id"]);
    assert_eq!(rows[0]["limit_share_percent"], 35);
    assert_eq!(rows[0]["five_hour_share_percent"], 12);
    assert_eq!(rows[1]["limit_share_percent"], Value::Null);

    let again = send("account.import.preview", args.clone());
    assert_eq!(
        send("account.import.confirm", confirm(&again))["result"],
        json!({"accounts":0,"pins":0,"roles":0})
    );
    assert_eq!(
        send("account.plan.get", get.clone())["result"],
        first["result"]
    );

    // A common change reaches the imported project until its first native edit.
    let mut modern = core.connect();
    greeting["features"] = json!(["accounts", "account_plan", "account_limit_policy"]);
    core.write(&mut *modern, &greeting);
    assert_eq!(core.read(&mut *modern)["t"], "welcome");
    let mut policy = |id, op, args| {
        let reply = core.request(&mut *modern, id, op, args);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    };
    let inherited = policy(1, "account.limit_policy.get", get.clone());
    assert_eq!(inherited.get("override"), Some(&Value::Null));
    assert_eq!(inherited["effective"]["action"], "move");
    let common = policy(2, "account.limit_policy.get", json!({}));
    let waiting = policy(
        3,
        "account.limit_policy.set",
        json!({
            "expected_revision":common["revision"],
            "policy":{"used_percent":99,"action":"wait_for_reset"}
        }),
    );
    assert_eq!(
        send("account.plan.get", get.clone())["result"]["plan"]["auto_move"],
        false
    );
    policy(
        4,
        "account.limit_policy.set",
        json!({
            "expected_revision":waiting["revision"], "policy":common["effective"]
        }),
    );
    let first = send("account.plan.get", get.clone());
    assert_eq!(first["result"]["plan"]["auto_move"], true);

    let stale = send("account.import.preview", args.clone());
    let mut edited = first["result"]["plan"].clone();
    edited["auto_move"] = json!(false);
    edited["allowed"][0]["limit_share_percent"] = json!(27);
    edited["allowed"][0]["five_hour_share_percent"] = json!(8);
    edited["allowed"][0]["spend_cap"] =
        json!({"amount_minor":700,"currency":"USD","period":"week"});
    edited["allowed"].as_array_mut().unwrap().reverse();
    edited["overflow"] =
        json!([{"account_id":account("reserve")["id"],"client":"claude_code","maximum":null}]);
    let saved = send(
        "account.plan.set",
        json!({"project_id":PROJECT,"revision":first["result"]["revision"],"plan":edited}),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(
        send("account.import.confirm", confirm(&stale))["error"]["details"]["reason"],
        "destination_changed"
    );

    args["choices"]["accounts"] = json!([]);
    args["choices"]["pins"] = json!([{"skip":true}]);
    let keep = send("account.import.preview", args.clone());
    assert_eq!(
        send("account.import.confirm", confirm(&keep))["result"]["pins"],
        0
    );
    assert_eq!(
        send("account.plan.get", get.clone())["result"]["plan"],
        edited
    );

    args["choices"]["pins"] = json!([{"apply":true,"reduced":true}]);
    let source_path = dir.join("accounts.json");
    let source = fs::read(&source_path).unwrap();
    let mut extra: Value = serde_json::from_slice(&source).unwrap();
    extra["projects"][0]["accounts"] = json!(["two", "two", "reserve", "one", "missing"]);
    fs::write(&source_path, extra.to_string()).unwrap();
    let mut limited = args.clone();
    limited["choices"]["accounts"] = json!([{"ceiling":0}]);
    let reduced = send("account.import.preview", limited);
    let preview = &reduced["result"]["pins"][0];
    assert_eq!(preview["reduced"], json!(["two"]));
    assert_eq!(
        preview["omitted"],
        json!([
            {"source_id":"two","reason":"duplicate"},
            {"source_id":"reserve","reason":"in_overflow"},
            {"source_id":"one","reason":"zero_ceiling"},
            {"source_id":"missing","reason":"unmapped"}
        ])
    );
    fs::write(&source_path, source).unwrap();
    let reorder = send("account.import.preview", args.clone());
    assert_eq!(reorder["result"]["pins"][0]["plan"]["auto_move"], false);
    assert_eq!(
        send("account.import.confirm", confirm(&reorder))["result"]["pins"],
        1
    );
    edited["allowed"].as_array_mut().unwrap().reverse();
    assert_eq!(
        send("account.plan.get", get.clone())["result"]["plan"],
        edited
    );
    let after = send("account.list", json!({}));
    assert!(
        after["result"]["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["label"] == "two" && row["limit_ceiling_percent"] == 84)
    );

    args["choices"]["pins"][0]["quotas"] =
        json!([{"source_id":"two","limit_share_percent":null,"five_hour_share_percent":0}]);
    let mut live_args = args.clone();
    let clear = send("account.import.preview", args);
    let remaining = clear["result"]["pins"][0]["plan"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "implementation")
        .unwrap();
    assert_eq!(remaining["accounts"], json!(["one"]));
    assert_eq!(
        send("account.import.confirm", confirm(&clear))["result"]["pins"],
        1
    );
    edited["allowed"][0]["limit_share_percent"] = Value::Null;
    edited["allowed"][0]["five_hour_share_percent"] = json!(0);
    assert_eq!(send("account.plan.get", get)["result"]["plan"], edited);

    // A role's next session takes the first account to its burst cap while
    // the owner reviews a new quota. No saved account or pin changes.
    let db = rusqlite::Connection::open(db_path).unwrap();
    let terminal = uuid::Uuid::now_v7().to_string();
    let at = chrono::Utc::now().timestamp_millis();
    let account_id = account("two")["id"].as_str().unwrap();
    let burst = ade_core::pick::ActivePolicy::release()
        .account_rule(account_id)
        .burst_max;
    db.execute(
        "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
          env_names, cols, rows, state, generation, position, created_at, updated_at)
         VALUES (?1, ?2, '/fixture', '/fixture', '/fixture/shell', '[]', '[]', 80, 24,
          'exited', ?3, 0, ?4, ?4)",
        rusqlite::params![terminal, PROJECT, burst, at],
    )
    .unwrap();
    let record_start = |n: u32| {
        db.execute(
            "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
              core_instance, started_at, ended_at, end_reason, launch)
             VALUES (?1, ?2, 'ended', 'fixture', 'unknown', '/fixture', ?1, ?3, ?3, 'exited',
              json_object('account_id', ?4))",
            rusqlite::params![terminal, n, at, account_id],
        )
        .unwrap();
    };
    for n in 1..burst {
        record_start(n);
    }
    live_args["choices"]["pins"][0]["quotas"][0]["five_hour_share_percent"] = json!(19);
    let implementation_order = |reply: &Value| {
        reply["result"]["pins"][0]["plan"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "implementation")
            .unwrap()["accounts"]
            .clone()
    };
    let before_start = send("account.import.preview", live_args.clone());
    assert_eq!(implementation_order(&before_start), json!(["two", "one"]));
    record_start(burst);
    let after_start = send("account.import.preview", live_args);
    assert_eq!(implementation_order(&after_start), json!(["one"]));
    assert_eq!(
        send("account.import.confirm", confirm(&before_start))["result"]["pins"],
        1
    );
    edited["allowed"][0]["five_hour_share_percent"] = json!(19);
    assert_eq!(
        send("account.plan.get", json!({"project_id":PROJECT}))["result"]["plan"],
        edited
    );
}
