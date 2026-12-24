//! The store is open and one read fails. The caller hears that, and not that its session or its
//! right is gone, since both are still there (control.md 3.2 and 3.4).

use rusqlite::{Error, ffi, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Client, Core, FEATURES, now, ok};
use crate::ipc::control::callers::unreadable;
use ade_platform::fake::FakeContainment;

const PROOF: &str = "ZGVzaw==";
const SESSIONS: &str = "control_sessions";
/// A part of every read of a role.
const ROLES: &str = "role_profiles";

/// Takes the table out of the open store, so that each read of it fails. Its rows stay.
fn take_away(core: &Core, table: &str) {
    let rename = format!("ALTER TABLE {table} RENAME TO {table}_away");
    core.db().execute_batch(&rename).unwrap();
}

fn give_back(core: &Core, table: &str) {
    let rename = format!("ALTER TABLE {table}_away RENAME TO {table}");
    core.db().execute_batch(&rename).unwrap();
}

fn unavailable() -> Value {
    json!({
        "t":"bye", "code":"store_unavailable", "message":"The store is unavailable",
        "reconnect_after_ms":null, "details":{"state":"unavailable"}
    })
}

/// A ready core that has the session `desk`.
async fn core_with_session() -> Core {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    let project = core.project("team");
    let digest = Sha256::digest(PROOF);
    core.db()
        .execute(
            "INSERT INTO control_sessions VALUES ('desk', ?1, 'lead', ?2, ?3, ?4)",
            params![project, digest.as_slice(), now(), now() + 60_000],
        )
        .unwrap();
    core
}

async fn session(core: &Core) -> (Client, Value) {
    let auth = json!({"scheme":"cli-approval","proof":PROOF});
    core.hello(core.owner_pid, Some(auth), FEATURES).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_could_not_be_read_is_not_unknown() {
    let core = core_with_session().await;
    take_away(&core, SESSIONS);
    assert_eq!(session(&core).await.1, unavailable());
    give_back(&core, SESSIONS);
    let (_client, welcome) = session(&core).await;
    assert_eq!(welcome["principal"]["session"], "desk", "{welcome}");

    // Another program's lock. The fixture cannot lock the core out of a store that it has open.
    let busy = Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_BUSY), None);
    let bye: Value = serde_json::from_str(&unreadable(busy.into()).bye()).unwrap();
    assert_eq!(bye["code"], "store_unavailable");
    assert_eq!(bye["details"], json!({"state":"locked"}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_session_that_could_not_be_read_is_not_revoked() {
    let core = core_with_session().await;
    let (mut client, welcome) = session(&core).await;
    assert_eq!(welcome["principal"]["session"], "desk", "{welcome}");
    take_away(&core, SESSIONS);
    // The core looks at an open session each second.
    assert_eq!(client.read().await, unavailable());
    give_back(&core, SESSIONS);
    let (mut client, _) = session(&core).await;
    ok(&client.req("control.context", json!({})).await);
}

/// A hook of the same tab is let in as before: it needs no set, and its report would be lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_could_not_be_read_keeps_its_capability() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, launch) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    take_away(&core, ROLES);
    assert_eq!(core.capability(&launch).await.1, unavailable());
    let (_hook, welcome) = core.hello(launch.pid, None, FEATURES).await;
    assert_eq!(welcome["principal"]["kind"], "role", "{welcome}");
    assert_eq!(welcome["grants"][0]["ops"], json!(["adapter.report"]));
    give_back(&core, ROLES);
    let (_client, welcome) = core.capability(&launch).await;
    assert_eq!(welcome["principal"]["set"], "lead", "{welcome}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connected_role_that_could_not_be_read_is_not_revoked() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, launch) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let (mut client, welcome) = core.capability(&launch).await;
    assert_eq!(welcome["principal"]["set"], "lead", "{welcome}");
    take_away(&core, ROLES);
    client
        .send(&json!({"t":"req","id":1,"op":"control.context","args":{}}))
        .await;
    assert_eq!(client.read().await, unavailable());
    give_back(&core, ROLES);
    let (mut client, _) = core.capability(&launch).await;
    ok(&client.req("control.context", json!({})).await);
}
