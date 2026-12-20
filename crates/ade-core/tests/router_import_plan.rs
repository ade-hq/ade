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
    assert_eq!(pin["plan"]["managed"], false);
    assert_eq!(pin["plan"]["auto_move"], false);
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

    let stale = send("account.import.preview", args.clone());
    let mut edited = first["result"]["plan"].clone();
    edited["auto_move"] = json!(true);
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
    let reorder = send("account.import.preview", args.clone());
    assert_eq!(reorder["result"]["pins"][0]["plan"]["auto_move"], true);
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
}
