//! Who may read the commits that are not handed in yet (core-ipc.md 4.4.11): the callers of the
//! unsaved changes in the same scopes. `matrix.rs` has every set.

use rusqlite::params;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Core, FEATURES, read_proof, reason};
use crate::{
    ipc::{Features, owner_principal, welcome_with},
    wire::common::{AuthScheme, Principal, PrincipalKind},
};

const OP: &str = "worktree.commits";
const FEATURE: &str = "worktree_commits";
const OLDER: &str = "worktree_changes";

fn folder(core: &Core, project: &str, location: &str) -> String {
    let id = Uuid::now_v7().to_string();
    core.db()
        .execute(
            "INSERT INTO worktrees (id, project_id, path, location, origin, state, created_at,
                 updated_at)
             VALUES (?1, ?2, '/' || ?1, ?3, 'ade', 'missing', 1, 1)",
            params![id, project, location],
        )
        .unwrap();
    id
}

fn granted(welcome: &Value) -> bool {
    let grants = welcome["grants"].as_array().unwrap();
    let ops = |grant: &Value| grant["ops"].as_array().unwrap().contains(&json!(OP));
    grants.iter().any(ops)
}

/// The caller may read the folder, and then it is not there.
#[track_caller]
fn passes(answer: &Value) {
    assert_eq!(answer["error"]["code"], "conflict", "{answer}");
    let details = json!({"state": "missing"});
    assert_eq!(answer["error"]["details"], details, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_reads_the_commits_of_its_own_folder_only() {
    let core = Core::start_with_claude_managed_settings(r#"{"disableAllHooks":false}"#);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let foreign = core.project("other");
    let account = core.account(&mut owner).await;
    let main = folder(&core, &project, "main");
    let own = folder(&core, &project, "sibling");
    let elsewhere = folder(&core, &foreign, "main");
    let older = [FEATURES, &[OLDER]].concat();
    let with_commits = [FEATURES, &[FEATURE]].concat();

    for (set, all) in [("lead", true), ("worker", false)] {
        let (started, launch) = core.launch(&mut owner, &project, &account, set, set).await;
        core.db()
            .execute(
                "UPDATE roles SET worktree_id = ?1 WHERE id = ?2",
                params![own, started["role"]["id"].as_str().unwrap()],
            )
            .unwrap();
        let auth = || Some(json!({"scheme":"role-capability","proof":read_proof(&launch)}));
        let (mut client, welcome) = core.hello(launch.pid, auth(), &older).await;
        assert!(!granted(&welcome), "{welcome}");
        let refused = client.req(OP, json!({"worktree_id": own})).await;
        assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");

        let (mut client, welcome) = core.hello(launch.pid, auth(), &with_commits).await;
        assert!(granted(&welcome), "{welcome}");
        passes(&client.req(OP, json!({"worktree_id": own})).await);
        let answer = client.req(OP, json!({"worktree_id": main})).await;
        if all {
            passes(&answer);
        } else {
            reason(&answer, "outside_scope");
        }
        let answer = client.req(OP, json!({"worktree_id": elsewhere})).await;
        reason(&answer, "outside_scope");
    }

    let (mut person, _) = core.hello(core.owner_pid, None, &older).await;
    let refused = person.req(OP, json!({"worktree_id": main})).await;
    assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");
    let (mut person, _) = core.hello(core.owner_pid, None, &with_commits).await;
    for id in [&main, &own, &elsewhere] {
        passes(&person.req(OP, json!({"worktree_id": id})).await);
    }

    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        ..owner_principal(AuthScheme::Peer)
    };
    for (feature, expected) in [(OLDER, false), (FEATURE, true)] {
        let features = Features::requested(&[feature.to_owned()]);
        let welcome = welcome_with(&core.service(), &phone, features);
        assert_eq!(welcome.features.contains(&FEATURE.to_owned()), expected);
        let grants = welcome.grants.iter();
        let found = grants.flat_map(|grant| &grant.ops).any(|op| op == OP);
        assert_eq!(found, expected, "{feature}");
    }
}
