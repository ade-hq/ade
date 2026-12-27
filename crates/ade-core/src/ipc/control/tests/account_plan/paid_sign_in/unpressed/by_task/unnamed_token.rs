//! A task for a role at rest whose client names a token that no settings name
//! (docs/contracts/accounts.md 1.4).
use super::*;

/// Event: the plan's own sign-in ended while the worker stood, and its client names a token since. A
/// lead gives the worker the next task. The person is asked before the worker is stopped, and reads
/// that nobody knows who pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_asks_the_person_where_no_settings_name_the_token() {
    let (mut case, mut lead, role) = at_rest(AccountClient::ClaudeCode, "", Now::Token).await;
    gives(&case, &mut lead, &role.started).await;
    wait("the question to the person", || {
        let (state, reason, error) = queue(&case);
        assert_eq!((state.as_str(), &error), ("queued", &Value::Null));
        (reason.as_deref() == Some("approval_pending")).then_some(())
    })
    .await;
    // Two more looks at the queue.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let args = json!({"project_id": case.project});
    let list = case.owner.req("control.approval.list", args).await;
    let cards = ok(&list)["approvals"].as_array().unwrap().clone();
    let cards: Vec<_> = (cards.iter())
        .filter(|card| card["op"] == "task.dispatch")
        .collect();
    println!("{cards:?}");
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["reasons"], json!(["payer_unknown"]));
    let named = &cards[0]["subject"]["terms"]["paid_elsewhere"];
    assert_eq!(*named, json!({"kind": "way"}));
    still_at_rest(&case, &role);
}
