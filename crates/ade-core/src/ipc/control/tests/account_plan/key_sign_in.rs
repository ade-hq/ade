//! A Claude hook, the tab's shared wait and its durable proof of repair.

use super::*;
use crate::wire::tasks::TaskMailKept;

struct Session {
    started: Value,
    launch: Launch,
    peer: Client,
}

impl Session {
    async fn start(core: &Core, owner: &mut Client, pair: &Pair, linked: bool) -> Self {
        let (started, launch) = core
            .launch(owner, &pair.project, &pair.first.id, "worker", "worker")
            .await;
        let terminal = &started["terminal"];
        let peer = verified_claude(core, terminal, &launch, false).await;
        if linked {
            // Card 2 still prohibits launching on a linked key. Set the launch evidence only
            // after starting the stand-in. The real-client carrier exercises admission separately.
            key_without_limit::mark_key_without_limit(core, &pair.first);
            let handle = core.service().store_handle().unwrap();
            let _store = handle.lock().unwrap();
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE generations SET launch = json_set(launch, '$.adapter.uses_owned_key', json('true'))
                         WHERE terminal_id = ?1 AND n = ?2",
                        params![terminal["id"].as_str(), terminal["generation"].as_i64()],
                    )
                    .unwrap(),
                1
            );
        }
        Self {
            started,
            launch,
            peer,
        }
    }

    fn terminal(&self) -> &Value {
        &self.started["terminal"]
    }

    async fn reports(&mut self, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.launch.session);
        hook(&mut self.peer, &self.started["terminal"], event, payload).await;
    }

    async fn fails(&mut self, core: &Core, error: &str) -> i64 {
        self.reports("UserPromptSubmit", json!({"prompt":"Fix the build"}))
            .await;
        self.reports("StopFailure", json!({"error":error})).await;
        wait("the admitted failure hook", || {
            let end = &adapter(core, self.terminal())?["turn"]["end"];
            (end["code"] == error).then(|| end["at"].as_i64()).flatten()
        })
        .await
    }

    async fn tab(&self, owner: &mut Client) -> Value {
        let list = owner.req("terminal.list", json!({})).await;
        ok(&list)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == self.terminal()["id"])
            .unwrap()
            .clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_linked_claude_key_waits_after_the_authentication_failure() {
    for linked in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut session = Session::start(&core, &mut owner, &pair, linked).await;
        assert_eq!(
            session.tab(&mut owner).await["key_sign_in_refusal"],
            Value::Null
        );
        session.fails(&core, "server_error").await;
        assert_eq!(
            session.tab(&mut owner).await["key_sign_in_refusal"],
            Value::Null
        );

        session.fails(&core, "authentication_failed").await;
        let view = session.tab(&mut owner).await;
        let expected = if linked {
            json!({"account_id":pair.first.id})
        } else {
            Value::Null
        };
        assert_eq!(
            view["key_sign_in_refusal"], expected,
            "the typed auth failure"
        );
        if linked {
            assert_eq!(view["state"], "running");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_linked_key_stays_with_its_generation_after_a_core_restart() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let at = session.fails(&core, "authentication_failed").await;
    core.restart();

    let mut owner = core.owner().await;
    let view = session.tab(&mut owner).await;
    assert_eq!(view["state"], "running");
    assert_eq!(view["generation"], session.terminal()["generation"]);
    assert_eq!(
        view["key_sign_in_refusal"],
        json!({"account_id":pair.first.id})
    );
    let state = adapter(&core, session.terminal()).unwrap();
    assert_eq!(
        state["key_sign_in_refusal"],
        json!({"account_id":pair.first.id, "at":at})
    );

    let service = core.service();
    let handle = service.store_handle().unwrap();
    assert_eq!(
        service.pty.letter_kept(
            &service,
            &handle.lock().unwrap(),
            session.started["role"]["id"].as_str().unwrap(),
        ),
        Some(TaskMailKept::Key),
        "the sender sees the same wait after restart"
    );
}

// Put the durable times at the boundaries directly. The vendor carrier covers the actual check
// and replacement operations. No wall clock delay is needed to arrange equal times.
fn repaired(core: &Core, account: &Account, replaced: Option<i64>, checked: Option<(i64, i64)>) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let _store = handle.lock().unwrap();
    assert_eq!(
        core.db()
            .execute(
                "UPDATE accounts SET key_binding = json_set(key_binding, '$.replaced_at', ?2,
                 '$.check_requested_at', ?3, '$.check_accepted_at', ?4) WHERE id = ?1",
                params![
                    account.id,
                    replaced,
                    checked.map(|times| times.0),
                    checked.map(|times| times.1)
                ],
            )
            .unwrap(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_replacement_or_a_check_asked_strictly_after_refusal_lifts_the_wait() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let refused = session.fails(&core, "authentication_failed").await;
    let expected = json!({"account_id":pair.first.id});
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        expected
    );

    repaired(&core, &pair.first, None, Some((refused - 1, refused + 1)));
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        expected,
        "a later answer to an earlier check does not lift the wait"
    );
    repaired(
        &core,
        &pair.first,
        Some(refused),
        Some((refused, refused + 1)),
    );
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        expected,
        "equal time leaves the wait in place"
    );
    repaired(&core, &pair.first, None, Some((refused + 1, refused + 2)));
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        Value::Null
    );

    repaired(&core, &pair.first, None, None);
    let refused = session.fails(&core, "authentication_failed").await;
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        expected
    );
    repaired(&core, &pair.first, Some(refused + 1), None);
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        Value::Null
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_generation_keeps_the_linked_key_refusal_in_the_tab() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    session.fails(&core, "authentication_failed").await;
    ok(&owner
        .mutation("agent.stop", stop(&session.started), Uuid::now_v7())
        .await);
    let view = session.tab(&mut owner).await;
    assert_eq!(view["state"], "exited");
    assert_eq!(
        view["key_sign_in_refusal"],
        json!({"account_id":pair.first.id})
    );
}
