//! ADE-1138 join B1. Each request goes through the core with fixture accounts.
use super::*;
use crate::store::tasks::millis;

async fn stop_by_person(scene: &mut Scene) -> i64 {
    let mut args = stop(&scene.worker.started);
    args["stop_now"] = json!(true);
    let reply = scene
        .case
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&reply)["terminal"]["state"], "exited", "{reply}");
    let handle = store(&scene.case.core);
    let db = handle.lock().unwrap();
    let role = scene.worker.started["role"]["id"].as_str().unwrap();
    db.person_stop(role).unwrap().expect("a personal stop").1
}

fn refusal_count(scene: &Scene) -> i64 {
    scene
        .case
        .core
        .db()
        .query_row(
            "SELECT COUNT(*) FROM role_start_refusals WHERE project_id = ?1",
            [&scene.case.project],
            |row| row.get(0),
        )
        .unwrap()
}

fn capture_notices(scene: &Scene) {
    let service = scene.case.core.service();
    service.notifications.test_capture(&service);
}

async fn no_refusal(scene: &mut Scene) {
    assert_eq!(refusal_count(scene), 0, "a refusal was persisted");
    let tab = scene.tab().await;
    assert!(lines_of(&tab).is_empty(), "a refusal is visible: {tab}");
    assert_ne!(tab["waits"]["reason"], "start_refused", "{tab}");
    assert_eq!(tab["state"], "exited", "{tab}");
    assert_eq!(tab["generation"], 1, "{tab}");
    let service = scene.case.core.service();
    let shown = service.notifications.test_shown();
    assert!(shown.is_empty(), "a desktop notice was sent: {shown:?}");
    scene.case.nobody_launched();
}

fn full_plan(scene: &Scene) {
    plan(
        &scene.case.core,
        &scene.case.project,
        &[(&scene.case.own, None)],
        &[],
        false,
    );
    scene.stands_at(Limit::UsedUp, now() + HOUR);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn person_stop_precedes_the_full_plan_when_a_lead_starts_for_a_task() {
    let mut scene = Scene::new(Asked::Relaunch).await;
    let created = scene
        .pm
        .mutation(
            "task.create",
            json!({"project_id":scene.case.project, "kind":"research", "title":"Read the notes"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"];
    let id = &task["id"];
    assert_eq!(task["holder"]["holder"]["kind"], "role", "{task}");
    capture_notices(&scene);
    stop_by_person(&mut scene).await;
    full_plan(&scene);

    let args = json!({"project_id":scene.case.project,
        "role":{"key":"worker"}, "by_plan":true, "cwd":{"kind":"project"},
        "task":{"task_id":id, "purpose":"work", "note":"Summarize the notes."}});
    let reply = scene.pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        reply["error"]["details"]["reason"], "stopped_by_person",
        "{reply}"
    );
    no_refusal(&mut scene).await;
    let after = scene
        .page
        .req("task.get", json!({"task":{"task_id":id}}))
        .await;
    let after = &ok(&after)["task"];
    assert_eq!(after["holder"], task["holder"], "{after}");
    assert_eq!(after["state"], task["state"], "{after}");
    println!("ADE1138 join B1 task start held");
}

async fn decide_approval(scene: &mut Scene, id: &Value) -> i64 {
    let yes = json!({"approval_id":id, "decision":"approve"});
    let reply = scene.case.owner.req("control.approval.decide", yes).await;
    let approved = &ok(&reply)["approval"];
    assert_eq!(approved["state"], "approved", "{reply}");
    millis(approved["decided_at"].as_str().unwrap()).unwrap()
}

async fn relaunch_approval(scene: &mut Scene, after_stop: bool) -> (Value, Value) {
    // Ask for approval on the unplanned, silent account before changing its limits.
    scene.case.since_the_reading(&scene.case.own, Now::Silent);
    let args = scene.worker.args(1, json!({"session":"resume"}));
    let op = Uuid::now_v7();
    let asked = scene.pm.mutation("agent.relaunch", args.clone(), op).await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_eq!(reasons(&asked), json!(["payer_unknown"]), "{asked}");
    let proof = asked["error"]["details"]["approval_id"].clone();
    capture_notices(scene);

    if after_stop {
        let stopped_at = stop_by_person(scene).await;
        wait("a clock tick after Stop", || {
            (now() > stopped_at).then_some(())
        })
        .await;
        assert!(decide_approval(scene, &proof).await > stopped_at);
    } else {
        let approved_at = decide_approval(scene, &proof).await;
        wait("a clock tick after approval", || {
            (now() > approved_at).then_some(())
        })
        .await;
        assert!(stop_by_person(scene).await > approved_at);
    }
    full_plan(scene);
    // Keep the route on the session's own account so another candidate cannot hide
    // the vendor refusal or substitute a Claude copy-approval question.
    crate::ipc::control::tests::account_plan::choice::choose(
        &scene.case.core,
        &scene.worker.started["role"]["id"],
        &scene.case.own,
    );
    *scene.case.answer.lock().unwrap() = Some(USED_UP);
    scene.pm.id += 1;
    let frame = json!({"t":"req", "id":scene.pm.id, "op":"agent.relaunch", "op_id":op,
        "approval":{"approval_id":proof}, "args":args});
    scene.pm.send(&frame).await;
    (scene.pm.read().await, proof)
}

async fn approval_is_still_approved(scene: &mut Scene, proof: &Value) {
    let list = scene
        .case
        .owner
        .req(
            "control.approval.list",
            json!({"project_id":scene.case.project}),
        )
        .await;
    let card = ok(&list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == *proof)
        .expect("the approval card");
    assert_eq!(card["state"], "approved", "{card}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn person_stop_precedes_the_full_plan_with_an_older_relaunch_approval() {
    let mut scene = Scene::new(Asked::Relaunch).await;
    let (reply, proof) = relaunch_approval(&mut scene, false).await;
    assert_eq!(
        reply["error"]["details"]["reason"], "stopped_by_person",
        "{reply}"
    );
    no_refusal(&mut scene).await;
    approval_is_still_approved(&mut scene, &proof).await;
    println!("ADE1138 join B1 earlier approval held");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn person_stop_during_the_vendor_question_leaves_no_refusal() {
    let (case, pm, worker) = chosen(AccountClient::ClaudeCode, Road::Resumed, Now::Plan).await;
    let page = page_of(&case.core).await;
    let mut scene = Scene {
        case,
        pm,
        worker,
        page,
    };
    capture_notices(&scene);
    *scene.case.answer.lock().unwrap() = Some(HELD);
    let questions = asked_who(&scene.case.own);
    let args = scene.worker.args(1, json!({"session":"resume"}));
    scene.pm.id += 1;
    let frame = json!({"t":"req", "id":scene.pm.id, "op":"agent.relaunch",
        "op_id":Uuid::now_v7(), "args":args});
    scene.pm.send(&frame).await;
    wait("the vendor question is held open", || {
        (asked_who(&scene.case.own) > questions).then_some(())
    })
    .await;
    let stopped = tokio::time::timeout(BOUND, stop_by_person(&mut scene)).await;
    // Give the pending question its answer even if Stop did not finish in time.
    scene.stands_at(Limit::UsedUp, now() + HOUR);
    *scene.case.answer.lock().unwrap() = Some(USED_UP);
    assert!(stopped.is_ok(), "Stop waited for the vendor question");
    let reply = scene.pm.read().await;
    // The existing in-flight stop check interrupts a request that has already seen this role.
    assert_eq!(reply["error"]["code"], "interrupted", "{reply}");
    assert_eq!(reply["error"]["details"]["phase"], "checking", "{reply}");
    no_refusal(&mut scene).await;
    println!("ADE1138 join B1 stop during vendor question");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_after_person_stop_still_records_the_vendor_refusal() {
    let mut scene = Scene::new(Asked::Relaunch).await;
    let (reply, proof) = relaunch_approval(&mut scene, true).await;
    assert_eq!(
        reply["error"]["details"]["reason"], "vendor_limit_reached",
        "{reply}"
    );
    assert_eq!(
        reply["error"]["details"]["account_id"], scene.case.own.id,
        "{reply}"
    );
    assert_eq!(refusal_count(&scene), 1);
    let line = scene.one_line().await;
    assert_eq!(line["action"], "relaunch", "{line}");
    assert_eq!(line["reason"], "vendor_limit_reached", "{line}");
    assert_eq!(scene.tab().await["generation"], 1);
    scene.case.nobody_launched();
    approval_is_still_approved(&mut scene, &proof).await;
    println!("ADE1138 join B1 later approval recorded refusal");
}
