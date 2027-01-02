//! The three settings of the folder cleanup (core-ipc 4.4.9 and 20): who reads and changes them, and
//! what the plan says of them.
use std::net::{TcpListener, TcpStream};

use rusqlite::params;
use tungstenite::{
    Message, WebSocket, client,
    client::IntoClientRequest,
    http::{HeaderValue, header},
};

use super::*;
use crate::settings::{CLEANUP_DAYS, CLEANUP_MODE, CLEANUP_PROJECT_MODE};

#[path = "document_language_phone.rs"]
mod document_language_phone;
#[path = "kept_free_refusals.rs"]
mod kept_free_refusals;

const FEATURE: &str = "worktree_cleanup";
const LATER: &str = "Only on Linux for now.";

fn start() -> Core {
    Core::start_with_claude_managed_settings(r#"{"disableAllHooks":false}"#)
}

/// On a system that cannot tell which programs work in a folder.
fn start_where_programs_are_untold() -> Core {
    let core = start();
    core.machine
        .set_faults(|faults| faults.programs_untold = true);
    core
}

/// The owner once the core is ready, with the feature that opens the plan.
async fn person(core: &Core) -> Client {
    core.owner().await;
    let features = [FEATURES, &[FEATURE]].concat();
    core.hello(core.owner_pid, None, &features).await.0
}

/// The arguments that name a setting. The project's mode needs its project, the others take none.
fn named(id: &str, project: &str) -> Value {
    if id == CLEANUP_PROJECT_MODE {
        json!({"id": id, "project_id": project})
    } else {
        json!({"id": id})
    }
}

fn valued(id: &str, project: &str, value: &Value) -> Value {
    let mut args = named(id, project);
    args["value"] = value.clone();
    args
}

async fn read(client: &mut Client, id: &str, project: &str) -> (Value, bool) {
    let response = client.req("settings.get", named(id, project)).await;
    let result = ok(&response);
    let configured = result["configured"].as_bool().unwrap();
    (result["value"].clone(), configured)
}

async fn set(owner: &mut Client, id: &str, project: &str, value: Value) {
    let args = valued(id, project, &value);
    let response = owner.req("settings.set", args).await;
    assert_eq!(ok(&response)["value"], value);
}

async fn plan(owner: &mut Client, project: &str) -> Value {
    let args = json!({"project_id": project});
    ok(&owner.req("worktree.cleanup.plan", args).await).clone()
}

/// The plan's three fields: the mode that holds, the project's own, the days.
async fn planned(owner: &mut Client, project: &str) -> Value {
    let plan = plan(owner, project).await;
    json!([plan["mode"], plan["project_mode"], plan["days"]])
}

fn write_saved(core: &Core, text: &str) {
    let state = core.service().platform.paths.dirs().state.clone();
    fs::write(state.join("ui-settings.json"), text).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_values_begin_as_the_contract_says_and_outlive_a_restart() {
    let mut core = start();
    let mut owner = person(&core).await;
    let project = core.project("team");
    let ids = [CLEANUP_MODE, CLEANUP_DAYS, CLEANUP_PROJECT_MODE];
    let defaults = [json!("suggest"), json!(3), json!("inherit")];
    for (id, default) in ids.iter().zip(&defaults) {
        assert_eq!(
            read(&mut owner, id, &project).await,
            (default.clone(), false)
        );
    }
    let listed = owner.req("settings.list", json!({})).await;
    for setting in ok(&listed)["settings"].as_array().unwrap() {
        assert_eq!(setting.get("not_yet"), None, "{setting}");
    }

    let chosen = [json!("off"), json!(14), json!("suggest")];
    for (id, value) in ids.iter().zip(&chosen) {
        set(&mut owner, id, &project, value.clone()).await;
    }
    drop(owner);
    core.restart();
    let mut owner = person(&core).await;
    for (id, value) in ids.iter().zip(&chosen) {
        assert_eq!(read(&mut owner, id, &project).await, (value.clone(), true));
    }
    assert_eq!(
        planned(&mut owner, &project).await,
        json!(["suggest", "suggest", 14])
    );

    for (id, default) in ids.iter().zip(&defaults) {
        let response = owner.req("settings.reset", named(id, &project)).await;
        assert_eq!(ok(&response)["value"], *default);
    }
    assert_eq!(
        planned(&mut owner, &project).await,
        json!(["suggest", "inherit", 3])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_project_goes_before_the_computer_and_no_folder_is_judged_otherwise() {
    let core = start();
    let mut owner = person(&core).await;
    let project = core.project("team");
    let other = core.project("other");
    // Both are answered from the registry, so the fixture needs no repository.
    for (location, pinned) in [("sibling", Some(1)), ("external", None)] {
        core.db()
            .execute(
                "INSERT INTO worktrees (id, project_id, path, location, origin, state, pinned_at,
                     created_at, updated_at)
                 VALUES (?1, ?2, '/' || ?1, ?3, 'ade', 'ready', ?4, 1, 1)",
                params![Uuid::now_v7().to_string(), project, location, pinned],
            )
            .unwrap();
    }
    let first = plan(&mut owner, &project).await;
    let mut reasons = Vec::new();
    for folder in first["folders"].as_array().unwrap() {
        reasons.push(folder["reason"].as_str().unwrap());
    }
    reasons.sort_unstable();
    assert_eq!(reasons, ["external", "pinned"], "{first}");

    for (computer, own, days, mode) in [
        ("off", "inherit", 3, "off"),
        ("off", "suggest", 0, "suggest"),
        ("suggest", "off", 90, "off"),
        ("suggest", "inherit", 7, "suggest"),
    ] {
        set(&mut owner, CLEANUP_MODE, &project, json!(computer)).await;
        set(&mut owner, CLEANUP_DAYS, &project, json!(days)).await;
        set(&mut owner, CLEANUP_PROJECT_MODE, &project, json!(own)).await;
        let plan = plan(&mut owner, &project).await;
        assert_eq!(
            json!([plan["mode"], plan["project_mode"], plan["days"]]),
            json!([mode, own, days])
        );
        assert_eq!(plan["folders"], first["folders"]);
        // One project's choice is not another's.
        assert_eq!(
            read(&mut owner, CLEANUP_PROJECT_MODE, &other).await,
            (json!("inherit"), false)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_outside_the_allowed_ones_is_refused_and_changes_nothing() {
    let core = start_where_programs_are_untold();
    let mut owner = person(&core).await;
    let project = core.project("team");
    for (id, values, expected) in [
        (
            CLEANUP_DAYS,
            vec![json!(-1), json!(91), json!(1.5), json!("3"), Value::Null],
            "an integer from 0 to 90",
        ),
        (
            CLEANUP_MODE,
            vec![json!("inherit"), json!("weekly"), json!(true)],
            "off, suggest",
        ),
        (
            CLEANUP_PROJECT_MODE,
            vec![json!("weekly"), json!(0)],
            "inherit, off, suggest",
        ),
    ] {
        for value in values {
            let args = valued(id, &project, &value);
            let refused = owner.req("settings.set", args).await;
            assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
            assert_eq!(refused["error"]["details"]["expected"], expected);
        }
    }
    assert_eq!(
        planned(&mut owner, &project).await,
        json!(["suggest", "inherit", 3])
    );
}

/// Event: a program works in a folder, the system cannot tell, and the folder goes under it. A mode
/// that is saved there all the same is shown, and the plan says that it does not hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_is_not_taken_before_the_core_can_do_it() {
    let core = start_where_programs_are_untold();
    let mut owner = person(&core).await;
    let project = core.project("team");
    for id in [CLEANUP_MODE, CLEANUP_PROJECT_MODE] {
        let args = valued(id, &project, &json!("automatic"));
        let refused = owner.req("settings.set", args).await;
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        assert_eq!(refused["error"]["message"], LATER);
        assert_eq!(refused["error"]["details"]["reason"], "not_yet_available");
        assert!(!read(&mut owner, id, &project).await.1, "{id} was saved");
    }

    let own = format!("{project}/{CLEANUP_PROJECT_MODE}");
    for (saved, computer, project_mode, fields) in [
        (
            json!({CLEANUP_MODE: "automatic"}),
            "automatic",
            "inherit",
            json!(["automatic", "inherit", 3]),
        ),
        (
            json!({&own: "automatic"}),
            "suggest",
            "automatic",
            json!(["automatic", "automatic", 3]),
        ),
        (
            json!({CLEANUP_MODE: "automatic", &own: "suggest"}),
            "automatic",
            "suggest",
            json!(["suggest", "suggest", 3]),
        ),
    ] {
        write_saved(&core, &saved.to_string());
        assert_eq!(read(&mut owner, CLEANUP_MODE, &project).await.0, computer);
        assert_eq!(
            read(&mut owner, CLEANUP_PROJECT_MODE, &project).await.0,
            project_mode
        );
        assert_eq!(planned(&mut owner, &project).await, fields, "{saved}");
        let plan = plan(&mut owner, &project).await;
        assert_eq!(plan["automatic_available"], false);
    }

    write_saved(&core, "not JSON");
    assert_eq!(planned(&mut owner, &project).await[0], "off");
}

/// The values that a client may offer, by `settings.get` and by `settings.list`.
async fn offered(owner: &mut Client, id: &str, project: &str) -> Value {
    let get = owner.req("settings.get", named(id, project)).await;
    let offered = ok(&get)["setting"]["allowed"].clone();
    let list = owner.req("settings.list", json!({})).await;
    let listed = ok(&list)["settings"].as_array().unwrap();
    let listed = listed.iter().find(|setting| setting["id"] == id).unwrap();
    assert_eq!(listed["allowed"], offered);
    offered
}

/// The refusal above is for a system that cannot tell the programs in a folder. One that can takes
/// the mode, for the computer and for a project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_is_offered_and_taken_only_where_the_programs_in_a_folder_are_told() {
    let core = start_where_programs_are_untold();
    let mut owner = person(&core).await;
    let project = core.project("team");
    let own = ["inherit", "off", "suggest", "automatic"];
    assert_eq!(
        offered(&mut owner, CLEANUP_MODE, &project).await,
        json!(own[1..3])
    );
    assert_eq!(
        offered(&mut owner, CLEANUP_PROJECT_MODE, &project).await,
        json!(own[..3])
    );
    drop(owner);

    let core = start();
    let mut owner = person(&core).await;
    let project = core.project("team");
    let root = core.service().projects_root();
    let told = ade_platform::processes_in(&root).is_some();
    assert!(told || std::env::consts::OS != "linux");
    if !told {
        return;
    }
    assert_eq!(
        offered(&mut owner, CLEANUP_MODE, &project).await,
        json!(own[1..])
    );
    assert_eq!(
        offered(&mut owner, CLEANUP_PROJECT_MODE, &project).await,
        json!(own)
    );
    for (id, expected) in [
        (CLEANUP_MODE, "off, suggest, automatic"),
        (CLEANUP_PROJECT_MODE, "inherit, off, suggest, automatic"),
    ] {
        let args = valued(id, &project, &json!("weekly"));
        let refused = owner.req("settings.set", args).await;
        assert_eq!(refused["error"]["details"]["expected"], expected);
    }

    set(&mut owner, CLEANUP_MODE, &project, json!("automatic")).await;
    assert_eq!(
        planned(&mut owner, &project).await,
        json!(["automatic", "inherit", 3])
    );
    set(&mut owner, CLEANUP_MODE, &project, json!("off")).await;
    set(
        &mut owner,
        CLEANUP_PROJECT_MODE,
        &project,
        json!("automatic"),
    )
    .await;
    let plan = plan(&mut owner, &project).await;
    assert_eq!(plan["mode"], "automatic");
    assert_eq!(plan["project_mode"], "automatic");
    assert_eq!(plan["automatic_available"], true);
}

/// Event: an agent short of disk space changes the cleanup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roles_and_ade_read_the_settings_and_change_none() {
    use sha2::{Digest, Sha256};

    let core = start();
    let mut owner = person(&core).await;
    let project = core.project("team");
    let foreign = core.project("other");
    let account = core.account(&mut owner).await;
    set(&mut owner, CLEANUP_DAYS, &project, json!(5)).await;
    set(&mut owner, CLEANUP_PROJECT_MODE, &project, json!("off")).await;
    let expected = [
        (CLEANUP_MODE, json!("suggest"), json!("off")),
        (CLEANUP_DAYS, json!(5), json!(90)),
        (CLEANUP_PROJECT_MODE, json!("off"), json!("suggest")),
    ];

    let mut callers = Vec::new();
    for key in ["pm", "worker"] {
        let (_, process) = core.launch(&mut owner, &project, &account, key, key).await;
        callers.push((key, core.capability(&process).await.0));
    }
    core.db()
        .execute(
            "INSERT INTO control_sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                "lead-desk",
                project,
                "lead",
                Sha256::digest(b"c2Vzc2lvbg==").as_slice(),
                now(),
                now() + 60_000
            ],
        )
        .unwrap();
    let session = json!({"scheme":"cli-approval","proof":"c2Vzc2lvbg=="});
    let outside = json!({"scheme":"cli-approval"});
    for (key, auth) in [("ade session", session), ("ade", outside)] {
        let (client, _) = core.hello(core.owner_pid, Some(auth), FEATURES).await;
        callers.push((key, client));
    }

    for (key, caller) in &mut callers {
        for (id, value, wanted) in &expected {
            for (op, args) in [
                ("settings.set", valued(id, &project, wanted)),
                ("settings.set", valued(id, &project, &json!("automatic"))),
                ("settings.reset", named(id, &project)),
            ] {
                reason(&caller.req(op, args).await, "owner_only");
            }
            // Without a session `ade` has no project to read (core-ipc 20).
            let get = caller.req("settings.get", named(id, &project)).await;
            if *key == "ade" && *id == CLEANUP_PROJECT_MODE {
                reason(&get, "outside_scope");
            } else {
                assert_eq!(ok(&get)["value"], *value, "{key}");
            }
        }
        let args = named(CLEANUP_PROJECT_MODE, &foreign);
        reason(&caller.req("settings.get", args).await, "outside_scope");
    }
    for (id, value, _) in &expected {
        assert_eq!(read(&mut owner, id, &project).await.0, *value);
    }
}

struct Phone(WebSocket<TcpStream>, u32);

impl Phone {
    fn connect(address: std::net::SocketAddr, auth: Value) -> Self {
        let stream = TcpStream::connect_timeout(&address, BOUND).unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        stream.set_write_timeout(Some(BOUND)).unwrap();
        let mut request = format!("ws://{address}/core")
            .into_client_request()
            .unwrap();
        let origin = HeaderValue::from_str(&format!("http://{address}")).unwrap();
        request.headers_mut().insert(header::ORIGIN, origin);
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("ade-core.1"),
        );
        let mut phone = Self(client(request, stream).expect("WebSocket upgrade").0, 0);
        let welcome = phone.exchange(
            &json!({"t":"hello","protocol":{"versions":[1]},"client":{"name":"phone-fixture","version":"1"},"features":["agents","control",FEATURE],"auth":auth}),
        );
        assert_eq!(welcome["t"], "welcome", "{welcome}");
        phone
    }

    fn exchange(&mut self, frame: &Value) -> Value {
        let text = Message::Text(frame.to_string().into());
        self.0.send(text).unwrap();
        serde_json::from_str(self.0.read().unwrap().to_text().unwrap()).unwrap()
    }

    fn req(&mut self, op: &str, args: &Value) -> Value {
        self.1 += 1;
        self.exchange(&json!({"t":"req","id":self.1,"op":op,"args":args}))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_phone_reads_these_three_settings_and_no_other() {
    let core = start();
    let mut owner = person(&core).await;
    let project = core.project("team");
    set(&mut owner, CLEANUP_MODE, &project, json!("off")).await;
    set(&mut owner, CLEANUP_DAYS, &project, json!(5)).await;
    set(&mut owner, CLEANUP_PROJECT_MODE, &project, json!("suggest")).await;

    // The fixture binds the actual LAN listener to loopback.
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let listener = json!({"enabled":true,"port":address.port()});
    let lan = owner.req("lan.configure", listener).await;
    assert_eq!(ok(&lan)["state"], "listening");
    let code = ok(&owner.req("lan.pairing_code", json!({})).await)["code"].clone();
    let mut pairing = Phone::connect(address, json!({"scheme":"phone-pairing"}));
    let pair = pairing.req("device.pair", &json!({"code":code,"name":"Fixture phone"}));
    let proof = ok(&pair)["token"].clone();
    let mut phone = Phone::connect(address, json!({"scheme":"phone-session","proof":proof}));

    for (id, value) in [
        (CLEANUP_MODE, json!("off")),
        (CLEANUP_DAYS, json!(5)),
        (CLEANUP_PROJECT_MODE, json!("suggest")),
    ] {
        let get = phone.req("settings.get", &named(id, &project));
        assert_eq!(ok(&get)["value"], value);
        for (op, args) in [
            ("settings.set", valued(id, &project, &value)),
            ("settings.reset", named(id, &project)),
        ] {
            reason(&phone.req(op, &args), "owner_only");
        }
    }
    for setting in crate::settings::REGISTRY.iter() {
        if ![
            CLEANUP_MODE,
            CLEANUP_DAYS,
            CLEANUP_PROJECT_MODE,
            "document_language",
            "project_document_language",
        ]
        .contains(&setting.id.as_str())
        {
            let args = json!({"id": setting.id, "project_id": project});
            reason(&phone.req("settings.get", &args), "owner_only");
        }
    }
    reason(&phone.req("settings.list", &json!({})), "owner_only");
    assert_eq!(
        planned(&mut owner, &project).await,
        json!(["suggest", "suggest", 5])
    );
}
