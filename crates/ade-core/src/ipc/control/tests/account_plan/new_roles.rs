//! The app-wide permission of new roles and its separate action (control.md 4.1, 6.2 and 12.3).
use rusqlite::OptionalExtension;

use super::{
    role_profile::{language, relaunch, start_args},
    *,
};
use crate::{
    ipc::control::grants,
    settings::REGISTRY,
    wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        requests::Request,
    },
};

const SETTING: &str = "new_roles_permission";
const APPLY: &str = "role.apply_permission_default";

fn full_access(launch: &Launch) -> bool {
    launch
        .args
        .windows(2)
        .any(|pair| pair == ["--permission-mode", "bypassPermissions"])
}

async fn choose(owner: &mut Client, permission: &str) {
    let args = json!({"id":SETTING,"value":permission});
    assert_eq!(
        ok(&owner.req("settings.set", args).await)["value"],
        permission
    );
}

/// The value the window and the paired phone compare the roles with.
async fn shown(owner: &mut Client) -> Value {
    ok(&owner.req("core.status", json!({})).await)[SETTING].clone()
}

/// A start whose request carries `profile`, or none for null.
async fn start(caller: &mut Client, pair: &Pair, key: &str, profile: Value) -> Value {
    let mut args = start_args(pair, key);
    if !profile.is_null() {
        args["profile"] = profile;
    }
    let response = caller.mutation("agent.start", args, Uuid::now_v7()).await;
    ok(&response).clone()
}

async fn role(owner: &mut Client, pair: &Pair, key: &str) -> Value {
    let response = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    let roles = ok(&response)["roles"].as_array().unwrap();
    let role = roles.iter().find(|role| role["key"] == key);
    role.expect("the role is listed").clone()
}

/// The stored language and permission; `None` for a role with no row.
fn row(core: &Core, role: &Value) -> Option<(Option<String>, String)> {
    core.db()
        .query_row(
            "SELECT answer_language, permission FROM role_profiles WHERE role_id = ?1",
            [role["id"].as_str().unwrap()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_setting_begins_as_the_client_and_outlives_a_restart() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    assert_eq!(shown(&mut owner).await, "default");
    let (mut events, _) = core.hello(core.owner_pid, None, FEATURES).await;
    ok(&events
        .req("events.subscribe", json!({"topics":["core"]}))
        .await);

    choose(&mut owner, "full").await;
    let told = loop {
        let event = events.read().await;
        if event["name"] == "core.updated" && event["data"][SETTING] == "full" {
            break event;
        }
    };
    assert_eq!(told["data"]["core"]["state"], "ready", "{told}");
    let wrong = json!({"id":SETTING,"value":"everything"});
    let refused = owner.req("settings.set", wrong).await;
    assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");

    drop(events);
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    assert_eq!(shown(&mut owner).await, "full");
    let response = owner.req("settings.get", json!({"id":SETTING})).await;
    assert_eq!(ok(&response)["value"], "full");

    ok(&owner.req("settings.reset", json!({"id":SETTING})).await);
    assert_eq!(shown(&mut owner).await, "default");
}

/// Event: a PM that read a repository's text gives every later role work without prompts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_changes_the_setting_or_applies_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut callers = Vec::new();
    for key in ["pm", "lead", "worker"] {
        let (_, process) = core
            .launch(&mut owner, &pair.project, &pair.first.id, key, key)
            .await;
        callers.push(core.capability(&process).await.0);
    }
    let outside = json!({"scheme":"cli-approval"});
    callers.push(core.hello(core.owner_pid, Some(outside), FEATURES).await.0);
    for caller in &mut callers {
        for (op, args) in [
            ("settings.set", json!({"id":SETTING,"value":"full"})),
            ("settings.reset", json!({"id":SETTING})),
            (APPLY, json!({"permission":"default"})),
            (APPLY, json!({"permission":"full"})),
        ] {
            let response = caller.req(op, args).await;
            assert_eq!(response["error"]["code"], "permission_denied", "{response}");
            reason(&response, "owner_only");
        }
    }
    assert_eq!(shown(&mut owner).await, "default");
    let rows: i64 = core
        .db()
        .query_row("SELECT COUNT(*) FROM role_profiles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

/// The paired phone may write the new-role permission and both document language settings.
#[test]
fn the_phone_changes_this_setting_and_no_other() {
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        ..ipc::owner_principal(AuthScheme::Peer)
    };
    let answer = |op: &str, args: Value| {
        let request: Request =
            serde_json::from_value(json!({"t":"req","id":1,"op":op,"args":args})).unwrap();
        grants::coarse(&Caller::Owner, &phone, op, &request, true)
    };
    answer(APPLY, json!({"permission":"full"})).unwrap();
    let mut others = 0;
    for setting in REGISTRY.iter() {
        for (op, args) in [
            (
                "settings.set",
                json!({"id":setting.id,"value":setting.default}),
            ),
            ("settings.reset", json!({"id":setting.id})),
        ] {
            let result = answer(op, args);
            if [SETTING, "document_language", "project_document_language"]
                .contains(&setting.id.as_str())
            {
                result.unwrap();
            } else {
                let refusal = result.expect_err(&setting.id);
                assert_eq!(refusal.details["reason"], "owner_only", "{}", setting.id);
                others += 1;
            }
        }
    }
    assert!(others > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_role_copies_the_setting_once_whoever_starts_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    choose(&mut owner, "full").await;
    let full = json!({"answer_language":null,"permission":"full"});

    let plain = start(&mut owner, &pair, "plain", Value::Null).await;
    assert!(full_access(&last_launch(&core)));
    assert_eq!(plain["role"]["profile"], full);
    assert_eq!(
        plain["terminal"]["agent"]["profile"],
        json!({"answer_language":"en","permission":"full"})
    );

    // The lead asks for nothing: the value is the owner's setting, not the lead's choice.
    let (_, process) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let (mut lead, _) = core.capability(&process).await;
    let (child, launch) = core
        .launch(&mut lead, &pair.project, &pair.first.id, "child", "worker")
        .await;
    assert!(full_access(&launch), "{:?}", launch.args);
    assert_eq!(role(&mut owner, &pair, "child").await["profile"], full);
    assert_eq!(child["role"]["key"], "child");

    // A language alone leaves the permission to the setting.
    let only = json!({"answer_language":"ru"});
    let spoken = start(&mut owner, &pair, "spoken", only).await;
    let launch = last_launch(&core);
    assert!(full_access(&launch), "{:?}", launch.args);
    assert_eq!(language(&launch), "English");
    assert_eq!(
        spoken["role"]["profile"],
        json!({"answer_language":"ru","permission":"full"})
    );

    // What the request names goes before the setting, now and at the next launch.
    let named = json!({"permission":"default"});
    let asked = start(&mut owner, &pair, "asked", named).await;
    assert!(!full_access(&last_launch(&core)));
    assert_eq!(asked["role"].get("profile"), None);
    assert_eq!(row(&core, &asked["role"]), None);
    relaunch(&mut owner, &asked, "new", json!({})).await;
    assert!(!full_access(&last_launch(&core)));

    // The copy is made once.
    choose(&mut owner, "default").await;
    assert_eq!(role(&mut owner, &pair, "plain").await["profile"], full);
    relaunch(&mut owner, &plain, "new", json!({})).await;
    assert!(full_access(&last_launch(&core)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_has_a_row_unless_both_values_are_the_defaults() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    for (key, profile, saved) in [
        ("plain", Value::Null, None),
        (
            "spoken",
            json!({"answer_language":"en"}),
            Some((Some("en".into()), "default".into())),
        ),
        (
            "free",
            json!({"permission":"full"}),
            Some((None, "full".into())),
        ),
    ] {
        let started = start(&mut owner, &pair, key, profile).await;
        last_launch(&core);
        assert_eq!(row(&core, &started["role"]), saved, "{key}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_role_changes_only_when_the_owner_applies_the_setting() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let plain = start(&mut owner, &pair, "plain", Value::Null).await;
    last_launch(&core);
    let russian = json!({"answer_language":"ru"});
    let spoken = start(&mut owner, &pair, "spoken", russian).await;
    last_launch(&core);
    let free = json!({"permission":"full"});
    start(&mut owner, &pair, "free", free.clone()).await;
    last_launch(&core);
    // OpenCode has no account here, so two roles come to it in the store.
    for (key, profile) in [("carried", free), ("open", Value::Null)] {
        let started = start(&mut owner, &pair, key, profile).await;
        last_launch(&core);
        ok(&owner
            .mutation("agent.stop", stop(&started), Uuid::now_v7())
            .await);
        core.db()
            .execute(
                "UPDATE roles SET client = 'open_code2' WHERE id = ?1",
                [started["role"]["id"].as_str().unwrap()],
            )
            .unwrap();
    }

    // The setting alone, which is also «Not now»: a role with no row and one whose row says
    // `default` still launch as the client.
    choose(&mut owner, "full").await;
    let plain = relaunch(&mut owner, &plain, "new", json!({})).await;
    assert!(!full_access(&last_launch(&core)));
    let spoken = relaunch(&mut owner, &spoken, "new", json!({})).await;
    assert!(!full_access(&last_launch(&core)));
    assert_eq!(row(&core, &plain["role"]), None);

    // A window that still shows the older value changes nothing.
    let stale = owner.req(APPLY, json!({"permission":"default"})).await;
    assert_eq!(stale["error"]["code"], "conflict", "{stale}");
    assert_eq!(stale["error"]["details"]["state"], "setting_changed");
    assert_eq!(
        row(&core, &role(&mut owner, &pair, "free").await),
        Some((None, "full".into()))
    );

    let applied = owner.req(APPLY, json!({"permission":"full"})).await;
    assert_eq!(
        ok(&applied),
        &json!({"changed":3,"unchanged":2,"unsupported":0})
    );
    assert_no_launch(&core);
    let saved = role(&mut owner, &pair, "spoken").await;
    assert_eq!(
        saved["profile"],
        json!({"answer_language":"ru","permission":"full"})
    );
    let carried = role(&mut owner, &pair, "carried").await;
    assert_eq!(row(&core, &carried), Some((None, "full".into())));
    let open = role(&mut owner, &pair, "open").await;
    assert_eq!(row(&core, &open), Some((None, "full".into())));

    // The running agent goes on as launched; its next launch takes the saved value.
    let tabs = owner
        .req("terminal.list", json!({"project_id":pair.project}))
        .await;
    let tab = ok(&tabs)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == plain["terminal"]["id"])
        .unwrap()
        .clone();
    assert_eq!(
        tab["agent"]["profile"],
        json!({"answer_language":"en"}),
        "{tab}"
    );
    relaunch(&mut owner, &plain, "new", json!({})).await;
    assert!(full_access(&last_launch(&core)));
    relaunch(&mut owner, &spoken, "new", json!({})).await;
    let launch = last_launch(&core);
    assert!(full_access(&launch), "{:?}", launch.args);
    assert_eq!(language(&launch), "English");

    // Lowering is the same action, for the roles on OpenCode too.
    choose(&mut owner, "default").await;
    let still = role(&mut owner, &pair, "plain").await;
    assert_eq!(still["profile"]["permission"], "full");
    let lowered = owner.req(APPLY, json!({"permission":"default"})).await;
    assert_eq!(
        ok(&lowered),
        &json!({"changed":5,"unchanged":0,"unsupported":0})
    );
    assert_eq!(row(&core, &still), None);
    assert_eq!(
        row(&core, &role(&mut owner, &pair, "spoken").await),
        Some((Some("ru".into()), "default".into()))
    );
    assert_eq!(row(&core, &carried), None);
    assert_eq!(row(&core, &open), None);
}
