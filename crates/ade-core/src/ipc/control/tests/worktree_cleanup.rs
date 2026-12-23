use super::{BOUND, Client, Core, FEATURES, Launch, ok, read_proof, reason};
use rusqlite::params;
use serde_json::{Value, json};
use uuid::Uuid;

const FEATURE: &str = "worktree_cleanup";

/// A connection of the owner, or of a role, that asks for the feature or does not.
async fn connect(core: &Core, launch: Option<&Launch>, cleanup: bool) -> (Client, Value) {
    let mut features = FEATURES.to_vec();
    if cleanup {
        features.push(FEATURE);
    }
    let (pid, auth) = launch.map_or((core.owner_pid, None), |launch| {
        (
            launch.pid,
            Some(json!({"scheme":"role-capability","proof":read_proof(launch)})),
        )
    });
    let (client, welcome) = core.hello(pid, auth, &features).await;
    let negotiated = welcome["features"].as_array().unwrap();
    assert_eq!(negotiated.contains(&json!(FEATURE)), cleanup, "{welcome}");
    (client, welcome)
}

fn granted(welcome: &Value, op: &str) -> bool {
    welcome["grants"]
        .as_array()
        .unwrap()
        .iter()
        .any(|grant| grant["ops"].as_array().unwrap().contains(&json!(op)))
}

fn folder(core: &Core, project: &str) -> String {
    let id = Uuid::now_v7().to_string();
    core.db()
        .execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, branch,
                 state, created_at, updated_at)
             VALUES (?1, ?2, '/fix-login', '/fix-login', 'sibling', 'ade', 'fix-login', 'ready', 1, 1)",
            params![id, project],
        )
        .unwrap();
    id
}

async fn subscribe(client: &mut Client) -> Value {
    let response = client
        .req(
            "events.subscribe",
            json!({"topics": ["worktrees"], "snapshot": true}),
        )
        .await;
    ok(&response)["snapshot"]["worktrees"][0].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pin_is_shown_and_named_only_where_the_feature_was_negotiated() {
    let core = Core::start_with_claude_managed_settings(r#"{"disableAllHooks":false}"#);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, lead) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let id = folder(&core, &project);
    let pin = |pinned: bool| json!({"worktree_id": id, "pinned": pinned});
    let plan = json!({"project_id": project});
    let by_list = json!({"worktree_id": id, "cleanup": {"branch": "fix-login", "head": null}});

    let (mut plain, welcome) = connect(&core, None, false).await;
    for op in [
        "worktree.pin",
        "worktree.cleanup.plan",
        "worktree.cleanup.log",
    ] {
        assert!(!granted(&welcome, op), "{op}");
    }
    for (op, args) in [
        ("worktree.pin", pin(true)),
        ("worktree.cleanup.plan", plan.clone()),
        ("worktree.cleanup.log", plan.clone()),
    ] {
        let refused = plain.req(op, args).await;
        assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");
    }
    let refused = plain
        .mutation("worktree.remove", by_list.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
    assert_eq!(refused["error"]["details"]["pointer"], "/args/cleanup");
    let shown = subscribe(&mut plain).await;
    assert_eq!(shown["id"], id.as_str());
    assert_eq!(shown.get("pinned_at"), None);

    let (mut watching, _) = connect(&core, None, true).await;
    let shown = subscribe(&mut watching).await;
    assert_eq!(shown["pinned_at"], Value::Null);
    assert!(shown.get("pinned_at").is_some(), "{shown}");

    let (mut person, _) = connect(&core, None, true).await;
    let response = person.req("worktree.pin", pin(true)).await;
    let pinned_at = ok(&response)["worktree"]["pinned_at"].clone();
    assert!(pinned_at.is_string(), "{response}");
    for (client, expected) in [(&mut plain, None), (&mut watching, Some(&pinned_at))] {
        let event = client.read().await;
        assert_eq!(event["name"], "worktree.updated", "{event}");
        assert_eq!(event["data"]["worktree"].get("pinned_at"), expected);
    }

    // By the list the pin stops the person too.
    let refused = person
        .mutation("worktree.remove", by_list, Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "worktree_kept", "{refused}");
    assert_eq!(refused["error"]["details"], json!({"reason": "pinned"}));

    // The pin holds for both; each is told in a code it knows.
    let remove = json!({"worktree_id": id});
    for (cleanup, code) in [(false, "worktree_locked"), (true, "worktree_kept")] {
        let (mut role, welcome) = connect(&core, Some(&lead), cleanup).await;
        assert!(!granted(&welcome, "worktree.pin"));
        for op in ["worktree.cleanup.plan", "worktree.cleanup.log"] {
            assert_eq!(granted(&welcome, op), cleanup, "{op}");
        }
        let refused = role
            .mutation("worktree.remove", remove.clone(), Uuid::now_v7())
            .await;
        assert_eq!(refused["error"]["code"], code, "{refused}");
        assert_eq!(refused["error"]["details"], json!({"reason": "pinned"}));
        assert_eq!(refused["error"]["admitted"], false);
        if cleanup {
            let log = role.req("worktree.cleanup.log", plan.clone()).await;
            assert_eq!(*ok(&log), json!({"entries": [], "next": null}));
            reason(&role.req("worktree.pin", pin(false)).await, "owner_only");
        }
    }

    let response = person.req("worktree.pin", pin(false)).await;
    assert_eq!(ok(&response)["worktree"]["pinned_at"], Value::Null);
    let event = tokio::time::timeout(BOUND, watching.read()).await.unwrap();
    assert_eq!(event["data"]["worktree"]["pinned_at"], Value::Null);
}
