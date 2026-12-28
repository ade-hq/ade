//! A real queued dispatch crosses a linked-key sign-in refusal and a successful check.
use super::*;
use crate::ipc::control::tests::account_plan::key_sign_in::codex_check::{
    Vendor, close_turn, link_and_mark_handoff,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_dispatch_reaches_the_same_agent_once_after_its_linked_key_is_repaired() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut vendor = Vendor::start(&core).await;
    let mut team = Team::start(&core).await;
    let features = [FEATURES, &["key_sign_in_wait"]].concat();
    team.owner = core.hello(core.owner_pid, None, &features).await.0;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (worker, launch) = team.resume(&first, &launches).await;
    let terminal = &worker["terminal"];
    let args = team
        .assignment(&worker, "Keep the dispatch until the linked key works")
        .await;
    let task = args["task_id"].clone();

    let operations = core.service().pty.project_role_operations(&team.project);
    let (ready, held) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let fence = tokio::task::spawn_blocking(move || {
        let _guard = operations.lock().unwrap();
        ready.send(()).unwrap();
        let _ = released.blocking_recv();
    });
    held.await.unwrap();
    let response = dispatch(&mut team.owner, args).await;
    let queued = ok(&response)["queued_dispatch"]["op_id"].clone();
    assert!(
        queued.is_string(),
        "the original dispatch must be journaled: {response}"
    );

    // The queue is created on the bare resume, before Codex reports SessionStart.
    prove_codex(&core, terminal, &launch, true).await;

    // ADE-924 does not yet admit a new launch with a linked key. Model the already running
    // generation's key hand-out with the same fake store and slot used by the other 401 cases.
    link_and_mark_handoff(&core, &account, terminal);
    let rollout = account.home.join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    close_turn(
        &core,
        terminal,
        &rollout,
        "task_complete",
        Value::Null,
        Value::Null,
    )
    .await;
    vendor.next().await.send(Some(401)).unwrap();
    let refused = wait(
        "the running generation records the rejected linked key",
        || adapter(&core, terminal)?["key_sign_in_refusal"]["at"].as_i64(),
    )
    .await;
    release.send(()).unwrap();
    fence.await.unwrap();

    let detail = task_detail(&mut team.owner, &task).await;
    assert_eq!(detail["queued_dispatches"][0]["op_id"], queued);
    assert_eq!(detail["queued_dispatches"][0]["state"], "queued");
    assert_no_letter(&core, &worker);
    wait("the explicit check is asked after the refusal", || {
        (now() > refused).then_some(())
    })
    .await;
    let (checked, ()) = tokio::join!(
        team.owner
            .req("account.key_check", json!({"account_id":account.id})),
        async { vendor.next().await.send(Some(200)).unwrap() },
    );
    assert_eq!(ok(&checked)["payer"], "key");
    let list = team.owner.req("terminal.list", json!({})).await;
    let tab = ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .unwrap();
    assert!(tab["key_sign_in_refusal"].is_null(), "{tab}");

    let detail = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut team.owner, &task).await;
            if detail["queued_dispatches"][0]["state"] != "queued" {
                return detail;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("repair must deliver the queued dispatch to the same agent");
    let queue = &detail["queued_dispatches"][0];
    assert_eq!(queue["op_id"], queued);
    assert_eq!(
        queue["state"], "admitted",
        "repair must deliver the queued dispatch: {queue}"
    );
    assert_eq!(detail["holder"]["holder"]["role_id"], worker["role"]["id"]);
    let (mut agent, _) = core.capability(&launch).await;
    let inbox = agent.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["task_id"], task);
    let ack = agent
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await;
    assert_eq!(ok(&ack)["messages"][0]["delivery"]["state"], "acked");
    assert_eq!(
        ok(&agent.req("mail.inbox", json!({})).await)["messages"],
        json!([])
    );
    assert!(terminal_generation(&core, terminal, 2).is_some());
    assert!(launches.try_recv().is_err());
}
