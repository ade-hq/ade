//! What the replacement of an OpenCode role says before it starts (adapters.md 6.8). OpenCode keeps
//! a session in the database of the account's home, so there is no file for ADE to look for.
use super::{role_profile::start_args, *};

/// The role's running agent and its accounts, as the store has them for OpenCode.
fn on_opencode(core: &Core, started: &Value, pair: &Pair) {
    let mut db = core.db();
    let stored = db.transaction().unwrap();
    for account in [&pair.first, &pair.second] {
        let changed = stored.execute(
            "UPDATE accounts SET client = 'open_code2' WHERE id = ?1",
            [&account.id],
        );
        assert_eq!(changed.unwrap(), 1);
    }
    let role = stored.execute(
        "UPDATE roles SET client = 'open_code2' WHERE id = ?1",
        [started["role"]["id"].as_str()],
    );
    let generation = stored.execute(
        "UPDATE generations SET launch = json_set(launch,
           '$.client', 'open_code2', '$.session_id', 'ses_fixture',
           '$.adapter.binding.client', 'open_code2',
           '$.adapter.binding.session.client', 'open_code2',
           '$.adapter.binding.session.id', 'ses_fixture')
         WHERE terminal_id = ?1 AND n = 1",
        [started["terminal"]["id"].as_str()],
    );
    assert_eq!((role.unwrap(), generation.unwrap()), (1, 1));
    stored.commit().unwrap();
}

/// Event: the person opens the replacement of a working OpenCode role and goes on with its session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_preview_calls_no_opencode_session_missing() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let response = owner
        .mutation("agent.start", start_args(&pair, "worker"), Uuid::now_v7())
        .await;
    let started = ok(&response).clone();
    let launch = last_launch(&core);
    let _peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    on_opencode(&core, &started, &pair);

    // On another account the session is not there, and the words for it are not Codex's.
    for (account, available, via, reasons) in [
        (&pair.first, true, json!("relaunch"), json!([])),
        (&pair.second, false, Value::Null, json!(["plain_home"])),
    ] {
        let response = owner
            .req(
                "agent.handover_pack",
                json!({"role_id":started["role"]["id"],
                    "target":{"session":"resume", "account_id":account.id}}),
            )
            .await;
        let resume = &ok(&response)["resume"];
        assert_eq!(resume["reasons"], reasons, "{response}");
        assert_eq!(resume["available"], available, "{response}");
        assert_eq!(resume["via"], via, "{response}");
    }
}
