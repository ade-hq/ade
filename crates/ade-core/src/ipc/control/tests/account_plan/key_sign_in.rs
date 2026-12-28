//! A Claude hook, the tab's shared wait and its durable proof of repair.

use super::*;
use crate::wire::tasks::TaskMailKept;

mod announced_mail;
mod balance_stop;
mod claude_balance;
pub(super) mod codex_check;
mod overview;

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
            mark_linked(core, &pair.first, terminal);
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
        wait("the next prompt", || {
            adapter(core, self.terminal())?["turn"]["end"]
                .is_null()
                .then_some(())
        })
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

pub(super) fn mark_linked(core: &Core, account: &Account, terminal: &Value) {
    key_without_limit::mark_key_without_limit(core, account);
    mark_linked_launch(core, terminal);
}

fn mark_linked_launch(core: &Core, terminal: &Value) {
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
async fn a_refused_linked_key_stays_with_the_live_generation_on_window_reconnect() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let at = session.fails(&core, "authentication_failed").await;
    drop(owner);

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
        Some(TaskMailKept::KeySignIn),
        "the sender sees the same wait after the window reconnects"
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

async fn rejected_prompt(core: &Core, session: &mut Session) -> i64 {
    session
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id":"first","prompt":"Fix the build"}),
        )
        .await;
    session
        .reports(
            "StopFailure",
            json!({"prompt_id":"first","error":"authentication_failed"}),
        )
        .await;
    wait("the first turn's failure", || {
        let state = adapter(core, session.terminal())?;
        state["turn"]["end"]["at"].as_i64()
    })
    .await
}

async fn retry_prompt(core: &Core, session: &mut Session, refused: i64) {
    wait("a time after the refusal", || {
        (now() > refused).then_some(())
    })
    .await;
    session
        .reports(
            "UserPromptSubmit",
            json!({"prompt_id":"retry","prompt":"Try again"}),
        )
        .await;
    wait("the retry prompt", || {
        (adapter(core, session.terminal())?["last_prompt_submit"].as_i64()? > refused).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_answer_in_the_new_claude_turn_lifts_the_wait_before_stop() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let refused = rejected_prompt(&core, &mut session).await;
    retry_prompt(&core, &mut session, refused).await;
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        json!({"account_id":pair.first.id})
    );

    session
        .reports(
            "PostToolUse",
            json!({"prompt_id":"retry","tool_name":"Read"}),
        )
        .await;
    wait("the new turn's tool answer lifts the key wait", || {
        adapter(&core, session.terminal())?["key_sign_in_refusal"]
            .is_null()
            .then_some(())
    })
    .await;
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        Value::Null
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_tool_answer_from_the_refused_claude_turn_does_not_lift_the_wait() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let refused = rejected_prompt(&core, &mut session).await;
    retry_prompt(&core, &mut session, refused).await;
    session
        .reports(
            "PermissionRequest",
            json!({"prompt_id":"retry","tool_name":"Read"}),
        )
        .await;
    wait("the request in the new turn", || {
        (adapter(&core, session.terminal())?["binding"]["state"] == "waiting_approval")
            .then_some(())
    })
    .await;

    session
        .reports(
            "PostToolUse",
            json!({"prompt_id":"first","tool_name":"Read"}),
        )
        .await;
    wait("the late tool report was processed", || {
        (adapter(&core, session.terminal())?["binding"]["state"] == "running").then_some(())
    })
    .await;
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"],
        json!({"account_id":pair.first.id}),
        "the tool report belongs to the refused turn"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_failed_turns_unacknowledged_letter_returns_once_after_key_replacement() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let sent = owner.mutation("mail.send", json!({
        "project_id":pair.project, "to":{"kind":"role","role_id":session.started["role"]["id"]},
        "text":"Review the change"
    }), Uuid::now_v7()).await;
    let id = ok(&sent)["message"]["id"].as_str().unwrap();
    let (mut worker, _) = core.capability(&session.launch).await;
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"][0]["id"], id);
    let delivery = || -> (String, Option<i64>) {
        core.db()
            .query_row(
                "SELECT state, delivered_at FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let delivered = wait("the letter was handed to the generation", || {
        let (state, delivered) = delivery();
        (state == "delivered").then_some(delivered).flatten()
    })
    .await;

    let refused = session.fails(&core, "authentication_failed").await;
    assert_eq!(
        delivery().0,
        "delivered",
        "the failure did not acknowledge the letter"
    );
    let service = core.service();
    let handle = service.store_handle().unwrap();
    crate::tasks::mail::tick(
        &service,
        &mut handle.lock().unwrap(),
        delivered + service.mail.lease_ms,
    );
    assert_eq!(
        delivery().0,
        "queued",
        "the existing lease returned the letter"
    );
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(
        ok(&inbox)["messages"],
        json!([]),
        "the refusal still holds the returned letter"
    );

    repaired(&core, &pair.first, Some(refused + 1), None);
    let inbox = worker.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "the failed turn's letter came back once");
    assert_eq!(messages[0]["id"], id);
    ok(&worker.req("mail.ack", json!({"message_ids":[id]})).await);
    assert_eq!(
        ok(&worker.req("mail.inbox", json!({})).await)["messages"],
        json!([])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_letter_and_the_task_stay_queued_and_are_available_once_after_key_repair() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let refused = session.fails(&core, "authentication_failed").await;
    let to = json!({"kind":"role","role_id":session.started["role"]["id"]});
    let letter = owner
        .mutation(
            "mail.send",
            json!({"project_id":pair.project,"to":to,"text":"Review the change"}),
            Uuid::now_v7(),
        )
        .await;
    let message = &ok(&letter)["message"];
    assert_eq!(message["delivery"]["state"], "queued");
    assert_eq!(message["delivery"]["kept"], "key_sign_in");
    let task = owner
        .mutation(
            "task.create",
            json!({"project_id":pair.project,"title":"Check the build","kind":"routine"}),
            Uuid::now_v7(),
        )
        .await;
    let task_id = &ok(&task)["task"]["id"];
    let dispatch = owner
        .mutation(
            "task.dispatch",
            json!({"task_id":task_id,"to":to,"purpose":"work","note":"Build and report"}),
            Uuid::now_v7(),
        )
        .await;
    let dispatched = ok(&dispatch);
    assert_eq!(dispatched["unread_dispatch"]["kept"], "key_sign_in");
    assert_eq!(dispatched["queued_dispatch"], Value::Null);
    assert_no_launch(&core);

    let (mut worker, _) = core.capability(&session.launch).await;
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]), "during the wait");

    repaired(&core, &pair.first, None, Some((refused + 1, refused + 2)));
    let inbox = worker.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|item| item["id"] == message["id"])
            .count(),
        1
    );
    assert_eq!(
        messages
            .iter()
            .filter(|item| item["task_id"] == *task_id)
            .count(),
        1
    );
    let message_ids: Vec<_> = messages.iter().map(|item| item["id"].clone()).collect();
    ok(&worker
        .req("mail.ack", json!({"message_ids":message_ids}))
        .await);
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]), "already acknowledged");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_after_a_core_restart_waits_for_repair_of_the_refused_linked_key() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    reboot_policy(&mut owner, &session.started).await;
    let at = session.fails(&core, "authentication_failed").await;
    drop(owner);
    core.restart();

    let mut owner = core.owner().await;
    let view = session.tab(&mut owner).await;
    assert_eq!(view["state"], "lost");
    assert_eq!(view["generation"], session.terminal()["generation"]);
    assert_eq!(
        view["key_sign_in_refusal"],
        json!({"account_id":pair.first.id})
    );
    assert_eq!(
        adapter(&core, session.terminal()).unwrap()["key_sign_in_refusal"],
        json!({"account_id":pair.first.id,"at":at})
    );
    wait("recovery waiting on this key", || {
        let handle = core.service().store_handle().unwrap();
        let store = handle.lock().unwrap();
        let episode = store
            .open_episode(session.started["role"]["id"].as_str()?)
            .ok()??;
        (episode.wait_reason.as_deref() == Some("key_sign_in") && episode.attempts == 0)
            .then_some(())
    })
    .await;
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repairing_a_key_updates_a_lost_tab_in_a_window_after_core_restart() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let at = session.fails(&core, "authentication_failed").await;
    drop(owner);
    drop(session.peer);
    core.restart();

    let mut owner = core.owner().await;
    let tab_id = &session.started["terminal"]["id"];
    let listed = owner.req("terminal.list", json!({})).await;
    let lost = ok(&listed)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| &tab["id"] == tab_id)
        .unwrap();
    assert_eq!(lost["state"], "lost");
    assert_eq!(lost["key_sign_in_refusal"]["account_id"], pair.first.id);

    ok(&owner
        .req("events.subscribe", json!({"topics":["terminals"]}))
        .await);
    repaired(&core, &pair.first, Some(at + 1), None);
    let service = core.service();
    let handle = service.store_handle().unwrap();
    service
        .pty
        .owned_key_repaired(&service, &mut handle.lock().unwrap(), &pair.first.id);

    let update = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = owner.read().await;
            let tab = &event["data"]["terminal"];
            if event["name"] == "terminal.updated" && &tab["id"] == tab_id {
                return tab.clone();
            }
        }
    })
    .await
    .expect("the open window hears that the lost tab's key was repaired");
    assert_eq!(update["state"], "lost");
    assert!(update["key_sign_in_refusal"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_key_refusal_fields_require_both_agents_and_accounts() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    session.fails(&core, "authentication_failed").await;
    assert!(session.tab(&mut owner).await["key_sign_in_refusal"].is_object());

    for features in [&["agents"][..], &["accounts"][..]] {
        let (mut limited, _) = core.hello(core.owner_pid, None, features).await;
        let tab = session.tab(&mut limited).await;
        assert!(
            tab["key_sign_in_refusal"].is_null(),
            "the account reference needs both features"
        );
        assert!(tab["key_route_refusal"].is_null());
    }
}
