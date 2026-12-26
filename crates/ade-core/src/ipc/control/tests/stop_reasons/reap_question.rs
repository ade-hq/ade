//! What the owner is asked before `ade role reap` from outside (docs/contracts/control.md 5.3 and
//! 8): the question names the agents that the reap may take, not those it always keeps.

use super::*;

/// Asks from outside and returns the question's card.
async fn asks(outside: &mut Client, owner: &mut Client, args: &Value) -> Value {
    let reply = outside.req("role.reap", args.clone()).await;
    assert_eq!(reply["error"]["code"], "approval_required", "{reply}");
    let asked = reply["error"]["details"]["approval_id"].clone();
    let cards = owner.req("control.approval.list", json!({})).await;
    let cards = ok(&cards)["approvals"].as_array().unwrap();
    cards
        .iter()
        .find(|card| card["id"] == asked)
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reap_from_outside_names_only_those_it_may_take() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    let mut lead = team.lead(&core).await;
    // The owner started it, so no reap without a name takes it.
    let mine = team.worker(&core, "mine").await;
    let outside = json!({"scheme": "cli-approval"});
    let (mut outside, _) = core.hello(core.owner_pid, Some(outside), FEATURES).await;

    let nobody = json!({"project_id": team.project, "dry_run": false});
    let card = asks(&mut outside, &mut team.owner, &nobody).await;
    assert!(card["subject"]["text"].is_null(), "{card}");

    // A finished one: its task is over, and somebody else than the owner started it.
    let (done, work) = at_work(&core, &mut team, &mut lead, "done").await;
    let recall = json!({"assignment_id": work.assignment, "why": "Counted"});
    lead.does("task.recall", recall).await;
    {
        // The core writes nothing over these edits while its store is held.
        let shared = core.service().store_handle().unwrap();
        let _held = shared.lock().unwrap();
        let db = core.db();
        let closed = "UPDATE tasks SET state = 'closed' WHERE id = ?1";
        assert_eq!(db.execute(closed, [&work.task]).unwrap(), 1);
        let started = r#"UPDATE roles SET started_by = '{"kind":"cli"}' WHERE id = ?1"#;
        let role = done.started["role"]["id"].as_str();
        assert_eq!(db.execute(started, [role]).unwrap(), 1);
    }

    let args = json!({"project_id": team.project, "dry_run": true});
    let card = asks(&mut outside, &mut team.owner, &args).await;
    assert_eq!(card["subject"]["text"], "done", "{card}");
    let named = json!({"project_id": team.project, "role_ids": [mine.started["role"]["id"]]});
    let by_name = asks(&mut outside, &mut team.owner, &named).await;
    assert_eq!(by_name["subject"]["text"], "mine", "{by_name}");

    let decision = json!({"approval_id": card["id"], "decision": "approve"});
    ok(&team.owner.req("control.approval.decide", decision).await);
    outside.id += 1;
    let request = json!({"t": "req", "id": outside.id, "op": "role.reap", "args": args,
        "approval": {"approval_id": card["id"]}});
    outside.send(&request).await;
    let answer = outside.read().await;
    let answer = ok(&answer);
    // The reap itself still goes through both.
    let kept = answer["kept"].as_array().unwrap();
    let mine = kept.iter().find(|kept| kept["key"] == "mine");
    assert_eq!(mine.unwrap()["reason"], "owner_started", "{answer}");
    let reaped = answer["reaped"].as_array().unwrap();
    assert!(
        reaped.iter().chain(kept).any(|role| role["key"] == "done"),
        "{answer}"
    );
}
