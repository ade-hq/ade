//! The shared account wait and the one owner notification for a refused linked key.

use super::*;

const FEATURE: &str = "key_sign_in_wait";
const NOTICE: Stage = Stage::Core("notifications.owner_key_sign_in");

pub(super) async fn window(core: &Core) -> Client {
    drop(core.owner().await);
    let offered = [FEATURES, &[FEATURE]].concat();
    core.hello(core.owner_pid, None, &offered).await.0
}

pub(super) fn notices(core: &Core) -> usize {
    core.trace
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.stage == NOTICE)
        .count()
}

async fn start_other(core: &Core, owner: &mut Client, pair: &Pair) -> Session {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "reviewer", "reviewer")
        .await;
    let peer = verified_claude(core, &started["terminal"], &launch, false).await;
    Session {
        started,
        launch,
        peer,
    }
}

async fn retry_same_binding(
    core: &Core,
    owner: &mut Client,
    account: &Account,
    previous: &Value,
) -> Session {
    // Admit the stand-in as a subscription while card 2's spending guard is active. Restore
    // the entire binding verbatim, so this launch sees the same key and notification marker.
    let service = core.service();
    let store = service.store_handle().unwrap();
    let binding: String = {
        let _store = store.lock().unwrap();
        let db = core.db();
        let binding = db
            .query_row(
                "SELECT key_binding FROM accounts WHERE id = ?1",
                [&account.id],
                |row| row.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE accounts SET kind = 'subscription', key_binding = NULL WHERE id = ?1",
            [&account.id],
        )
        .unwrap();
        binding
    };
    let reply = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":previous["role"]["id"], "expect_generation":previous["terminal"]["generation"],
                "session":"new", "account_id":account.id
            }),
            Uuid::now_v7(),
        )
        .await;
    {
        let _store = store.lock().unwrap();
        core.db()
            .execute(
                "UPDATE accounts SET kind = 'api_key', key_binding = ?2 WHERE id = ?1",
                params![account.id, binding],
            )
            .unwrap();
    }
    let started = ok(&reply).clone();
    let launch = last_launch(core);
    let peer = verified_claude(core, &started["terminal"], &launch, false).await;
    mark_linked_launch(core, &started["terminal"]);
    Session {
        started,
        launch,
        peer,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_key_notifies_once_across_agents_retries_and_core_restart() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut first = Session::start(&core, &mut owner, &pair, false).await;
    let mut second = start_other(&core, &mut owner, &pair).await;
    mark_linked(&core, &pair.first, first.terminal());
    mark_linked_launch(&core, second.terminal());

    first.fails(&core, "authentication_failed").await;
    assert_eq!(
        first.tab(&mut owner).await["waits"]["reason"],
        "key_sign_in"
    );
    wait("the account notification", || {
        (notices(&core) > 0).then_some(())
    })
    .await;
    let renamed = owner
        .req(
            "account.update",
            json!({"account_id":pair.first.id, "label":"Renamed linked account"}),
        )
        .await;
    assert_eq!(ok(&renamed)["account"]["label"], "Renamed linked account");
    assert_eq!(ok(&renamed)["account"]["key"]["state"], "stored");
    second.fails(&core, "authentication_failed").await;
    assert_eq!(
        second.tab(&mut owner).await["waits"]["reason"],
        "key_sign_in"
    );
    let mut old = core.owner().await;
    assert_eq!(first.tab(&mut old).await["waits"], Value::Null);
    assert_eq!(second.tab(&mut old).await["waits"], Value::Null);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(notices(&core), 1, "another agent used the same binding");

    ok(&owner
        .mutation("agent.stop", stop(&first.started), Uuid::now_v7())
        .await);
    let stopped = first.tab(&mut owner).await;
    assert_eq!(stopped["state"], "exited");
    assert_eq!(stopped["waits"], Value::Null);
    assert_eq!(stopped["key_sign_in_refusal"]["account_id"], pair.first.id);
    first = retry_same_binding(&core, &mut owner, &pair.first, &first.started).await;
    first.fails(&core, "authentication_failed").await;
    assert_eq!(
        first.tab(&mut owner).await["waits"]["reason"],
        "key_sign_in"
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(
        notices(&core),
        1,
        "the person's retry used the same binding"
    );

    let previous = first.started.clone();
    drop((first, second, owner, old));
    core.restart();
    let mut owner = window(&core).await;
    let listed = owner.req("account.list", json!({})).await;
    let accounts = ok(&listed)["accounts"].as_array().unwrap();
    let account = accounts
        .iter()
        .find(|account| account["id"] == pair.first.id)
        .expect("the renamed key account after restart");
    assert_eq!(account["label"], "Renamed linked account");
    assert_eq!(account["key"]["state"], "stored");
    let mut first = retry_same_binding(&core, &mut owner, &pair.first, &previous).await;
    let refused = first.fails(&core, "authentication_failed").await;
    assert_eq!(
        first.tab(&mut owner).await["waits"]["reason"],
        "key_sign_in"
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(notices(&core), 1, "the binding survived the core restart");

    key_without_limit::mark_key_without_limit(&core, &pair.first);
    repaired(&core, &pair.first, Some(refused + 1), None);
    assert_eq!(first.tab(&mut owner).await["waits"], Value::Null);
    wait("the replacement is older than the next hook", || {
        (now() > refused + 1).then_some(())
    })
    .await;
    first.fails(&core, "authentication_failed").await;
    assert_eq!(
        first.tab(&mut owner).await["waits"]["reason"],
        "key_sign_in"
    );
    wait("the replacement key can notify once", || {
        (notices(&core) > 1).then_some(())
    })
    .await;
    assert_eq!(notices(&core), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_refused_linked_key_does_not_send_letters() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    session.fails(&core, "authentication_failed").await;
    assert_eq!(
        session.tab(&mut owner).await["key_sign_in_refusal"]["account_id"],
        pair.first.id
    );

    // Removing the linked key in another state leaves a running generation's refusal intact.
    // The live tab normally prevents either removal from the account settings.
    let handle = core.service().store_handle().unwrap();
    for text in ["After key removal", "After account removal"] {
        {
            let _store = handle.lock().unwrap();
            let sql = if text == "After key removal" {
                "UPDATE accounts SET key_binding = json_remove(
                    json_set(key_binding, '$.key.state', 'missing'), '$.slot') WHERE id = ?1"
            } else {
                "UPDATE accounts SET removed_at = updated_at WHERE id = ?1"
            };
            assert_eq!(core.db().execute(sql, [&pair.first.id]).unwrap(), 1);
        }
        let sent = owner
            .mutation(
                "mail.send",
                json!({
                    "project_id":pair.project,
                    "to":{"kind":"role","role_id":session.started["role"]["id"]},
                    "text":text
                }),
                Uuid::now_v7(),
            )
            .await;
        let delivery = &ok(&sent)["message"]["delivery"];
        assert_eq!(delivery["state"], "queued");
        assert_eq!(delivery["kept"], "key_sign_in", "{text}");
        assert_eq!(
            session.tab(&mut owner).await["key_sign_in_refusal"]["account_id"],
            pair.first.id
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_key_wait_keeps_a_letter_queued_and_yields_to_questions_and_permissions() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    let refused = session.fails(&core, "authentication_failed").await;
    let sent = owner
        .mutation(
            "mail.send",
            json!({
                "project_id":pair.project, "to":{"kind":"role","role_id":session.started["role"]["id"]},
                "text":"Review this change"
            }),
            Uuid::now_v7(),
        )
        .await;
    let delivery = &ok(&sent)["message"]["delivery"];
    assert_eq!(delivery["state"], "queued");
    assert_eq!(delivery["kept"], "key_sign_in");
    assert_eq!(
        session.tab(&mut owner).await["waits"]["reason"],
        "key_sign_in"
    );

    for (tool, reason) in [("AskUserQuestion", "question"), ("Bash", "permission")] {
        session
            .reports(
                "PermissionRequest",
                json!({"tool_name":tool,"tool_input":{}}),
            )
            .await;
        wait("the ordinary tool wait", || {
            let adapter = adapter(&core, session.terminal())?;
            (adapter["binding"]["state"] == "waiting_approval").then_some(())
        })
        .await;
        let tab = session.tab(&mut owner).await;
        assert_eq!(tab["waits"]["reason"], reason);
        assert_eq!(tab["key_sign_in_refusal"]["account_id"], pair.first.id);
        assert_eq!(tab["unread_mail"], true);
        session
            .reports(
                "Interrupt",
                json!({"source":"user","reason":"permission_denied","via":"terminal"}),
            )
            .await;
        wait("the tool wait to end", || {
            let adapter = adapter(&core, session.terminal())?;
            (adapter["binding"]["state"] != "waiting_approval").then_some(())
        })
        .await;
        assert_eq!(
            session.tab(&mut owner).await["waits"]["reason"],
            "key_sign_in"
        );
    }
    repaired(&core, &pair.first, Some(refused + 1), None);
    let (mut worker, _) = core.capability(&session.launch).await;
    let inbox = worker.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"][0]["id"], ok(&sent)["message"]["id"]);
}
