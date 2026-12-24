use super::*;
use crate::ipc::control::tests::account_plan::SAFE_CLAUDE_MANAGED_SETTINGS;

/// Event: the only account of another maker rests until morning, and at night the lead starts a
/// reviewer on the maker of the work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_under_a_same_maker_exception_waits_for_the_person() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    // Only the strictness stands between the lead and the start.
    let free = json!({"account_id":planner.account, "overage":"none"});
    ok(&owner.req("account.update", free).await);
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    let careful = json!({"step":"careful","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    (core.db())
        .execute("UPDATE projects SET strictness = ?1", [careful.to_string()])
        .unwrap();

    let args = json!({
        "project_id":planner.project, "role":{"key":"reader","title":"reader"},
        "client":"claude_code", "account_id":planner.account, "cwd":{"kind":"project"},
        "control":{"set":"reviewer"},
        "task":{"task_id":work.task,"purpose":"review","same_maker":{"why":"It is urgent"}},
    });
    let lead = &mut planner.lead_client;
    let asked = lead
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    let details = &asked["error"]["details"];
    assert_eq!(details["reasons"], json!(["strictness"]));
    assert!(core.launches.try_recv().is_err(), "launched before the yes");
    let task = detail(&mut owner, &work.task).await;
    assert_eq!(task["same_maker"], json!([]));

    let card = decide_dispatch(&mut owner, &details["approval_id"], "approve").await;
    let shown = &card["subject"]["same_maker"];
    assert_eq!(shown["task_id"], work.task);
    assert_eq!(shown["vendors"], json!(["anthropic"]));
    lead.id += 1;
    lead.send(&json!({
        "t":"req", "id":lead.id, "op":"agent.start", "op_id":Uuid::now_v7(),
        "approval":{"approval_id":card["id"]}, "args":args,
    }))
    .await;
    ok(&lead.read().await);
    core.launches.recv_timeout(BOUND).unwrap();
    let task = detail(&mut owner, &work.task).await;
    assert_eq!(task["same_maker"][0]["why"], "It is urgent");
    assert_eq!(task["holder"]["purpose"], "review");
}
