//! Who may read what an agent changed and Git does not have yet (core-ipc.md 4.4.10).

use rusqlite::params;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Core, FEATURES, read_proof, reason};

const OP: &str = "worktree.changes";
const FEATURE: &str = "worktree_changes";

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_reads_its_own_folder_and_a_lead_every_one_of_the_project() {
    let core = Core::start_with_claude_managed_settings(r#"{"disableAllHooks":false}"#);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let foreign = core.project("other");
    let account = core.account(&mut owner).await;
    let main = folder(&core, &project, "main");
    let own = folder(&core, &project, "sibling");
    let next = folder(&core, &project, "sibling");
    let elsewhere = folder(&core, &foreign, "main");
    let with_changes = [FEATURES, &[FEATURE]].concat();

    let everything = [&main, &own, &next];
    for (set, all) in [
        ("lead", true),
        ("duty", true),
        ("worker", false),
        ("reviewer", false),
        ("agent", false),
    ] {
        let (started, launch) = core.launch(&mut owner, &project, &account, set, set).await;
        let role = started["role"]["id"].as_str().unwrap();
        let auth = || Some(json!({"scheme":"role-capability","proof":read_proof(&launch)}));
        let (mut plain, welcome) = core.hello(launch.pid, auth(), FEATURES).await;
        assert!(!granted(&welcome), "{welcome}");
        let refused = plain.req(OP, json!({"worktree_id": main})).await;
        assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");

        let (mut client, welcome) = core.hello(launch.pid, auth(), &with_changes).await;
        assert!(granted(&welcome), "{welcome}");
        // Without a folder of its own a role works in the main one.
        for works_in in [None, Some(&own)] {
            core.db()
                .execute(
                    "UPDATE roles SET worktree_id = ?1 WHERE id = ?2",
                    params![works_in, role],
                )
                .unwrap();
            for id in everything {
                let answer = client.req(OP, json!({"worktree_id": id})).await;
                if all || id == works_in.unwrap_or(&main) {
                    // The caller may read it, and then the folder is not there.
                    assert_eq!(answer["error"]["code"], "conflict", "{set}: {answer}");
                    let details = json!({"state": "missing"});
                    assert_eq!(answer["error"]["details"], details, "{set}");
                } else {
                    reason(&answer, "outside_scope");
                }
            }
            let answer = client.req(OP, json!({"worktree_id": elsewhere})).await;
            reason(&answer, "outside_scope");
        }
    }

    let (mut plain, welcome) = core.hello(core.owner_pid, None, FEATURES).await;
    assert!(!granted(&welcome), "{welcome}");
    let refused = plain.req(OP, json!({"worktree_id": main})).await;
    assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");
    let (mut person, _) = core.hello(core.owner_pid, None, &with_changes).await;
    for id in everything.into_iter().chain([&elsewhere]) {
        let answer = person.req(OP, json!({"worktree_id": id})).await;
        assert_eq!(answer["error"]["code"], "conflict", "{answer}");
    }
}
