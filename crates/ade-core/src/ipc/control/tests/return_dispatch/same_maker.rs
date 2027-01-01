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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_key_without_a_limit_does_not_block_the_reviewer() {
    use crate::store::Change;
    use crate::wire::{
        account_keys::{AccountKey, AccountKeyState},
        accounts::AccountKind,
    };
    use ade_platform::{Interaction, SecretKey, SecretValue};

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": planner.account, "overage": "none"}),
        )
        .await);
    let work = planner
        .returned_worker(&core, &mut owner, "work-on-claude")
        .await;
    let careful = json!({"step":"careful","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    core.db()
        .execute("UPDATE projects SET strictness = ?1", [careful.to_string()])
        .unwrap();
    let candidate = owner.mutation("account.create", json!({"client":"codex","kind":"subscription","label":"Stand-in account","overage":"none"}), Uuid::now_v7()).await;
    let id = ok(&candidate)["account"]["id"].as_str().unwrap();
    {
        let service = core.service();
        let slot = Uuid::now_v7();
        let name = SecretKey {
            account: format!("account-key:{id}:{slot}"),
        };
        let stand_in =
            SecretValue::new(format!("stand-in-{}", Uuid::now_v7()).into_bytes()).unwrap();
        service
            .platform
            .secrets
            .set(&name, "Stand-in", &stand_in, Interaction::NotAllowed)
            .unwrap();
        let store = service.store_handle().unwrap();
        let mut store = store.lock().unwrap();
        let mut row = store.account(id).unwrap().unwrap();
        row.account.kind = AccountKind::ApiKey;
        row.account.key = Some(AccountKey {
            state: AccountKeyState::Stored,
            added_at: row.account.created_at.clone(),
            checked_at: row.account.created_at.clone(),
            previous_key_use: None,
            cleanup_pending: false,
            cleanup_op_id: None,
            slot: Some(slot),
            replaced_at: None,
            check_requested_at: None,
            check_accepted_at: None,
        });
        store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
    }

    let reviewing = owner.mutation("agent.start", json!({
        "project_id": planner.project, "role": {"key": "reader", "title": "Reader"},
        "client": "claude_code", "account_id": planner.account, "cwd": {"kind": "project"},
        "control": {"set": "reviewer"},
        "task": {"task_id": work.task, "purpose": "review", "same_maker": {"why": "No other maker can start"}},
    }), Uuid::now_v7()).await;
    ok(&reviewing);
    core.launches.recv_timeout(BOUND).unwrap();
    let task = detail(&mut owner, &work.task).await;
    assert_eq!(task["holder"]["purpose"], "review");
    assert!(
        task["same_maker"][0]["pool"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["account_id"] == id && row["reason"] == "key_spending_off")
    );
}
