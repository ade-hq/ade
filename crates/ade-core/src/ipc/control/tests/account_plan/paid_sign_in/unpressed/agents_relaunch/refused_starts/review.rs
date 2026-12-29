//! ADE-1138 R1 regressions. All accounts and client processes are fixtures.
use super::*;
use crate::{
    store::{
        Change,
        refused_starts::{Intent, Refusal, new_id},
    },
    wire::agents::{AdapterRoleState, RefusedAction, RefusedAsker, RefusedReason},
};

async fn prospective(scene: &mut Scene, key: &str, extra: Value) -> Value {
    let mut args = json!({
        "project_id": scene.case.project, "role": {"key": key, "title": key},
        "client": "claude_code", "account_id": scene.case.own.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}, "prompt": FIRST_PROMPT
    });
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let answer = scene.pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        answer["error"]["details"]["reason"], "vendor_limit_reached",
        "{answer}"
    );
    scene.case.nobody_launched();
    lines_of(&scene.askers_tab().await)
        .into_iter()
        .find(|line| line["new_role"]["key"] == key)
        .expect("the new role's refusal is at the asker")
}

async fn subscribed_role(page: &mut Client, id: &Value, profile: &str) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let frame = page.read_frame().await;
            let role = &frame["data"]["role"];
            if frame["name"] == "role.updated"
                && role["id"] == *id
                && role["profile"]["answer_language"] == profile
            {
                return role.clone();
            }
        }
    })
    .await
    .expect("ADE1138 R1 B3: ordinary role change was published")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_an_account_republishes_all_its_refusal_anchors() {
    let mut scene = Scene::new(Asked::Start).await;
    scene
        .refused(Asked::Start, Limit::UsedUp, now() + HOUR)
        .await;
    scene.one_line().await;
    prospective(&mut scene, "fresh", json!({})).await;
    let stopped = scene.tab().await["id"].clone();
    let asker = scene.askers_tab().await["id"].clone();
    let mut events = page_of(&scene.case.core).await;
    ok(&events
        .req(
            "events.subscribe",
            json!({"topics":["terminals", "accounts"]}),
        )
        .await);
    let removed = scene
        .page
        .mutation(
            "account.remove",
            json!({"account_id":scene.case.own.id}),
            Uuid::now_v7(),
        )
        .await;
    ok(&removed);

    let updated = tokio::time::timeout(BOUND, async {
        let mut updated = [false; 2];
        while !updated.into_iter().all(|sent| sent) {
            let frame = events.read_frame().await;
            if frame["name"] != "terminal.updated" {
                continue;
            }
            let tab = &frame["data"]["terminal"];
            for (seen, id) in updated.iter_mut().zip([&stopped, &asker]) {
                if tab["id"] == *id && lines_of(tab).is_empty() {
                    *seen = true;
                }
            }
        }
    })
    .await;
    assert!(
        updated.is_ok(),
        "ADE1138 R1 B1: account removal left an anchor stale"
    );
}

fn fixture_refusal(
    store: &crate::store::Store,
    project: &str,
    anchor: &str,
    key: &str,
    account: &str,
    at: i64,
) -> Refusal {
    let target = store.refused_target(project, key).unwrap();
    let new_role = target.role.is_none();
    Refusal {
        id: new_id(),
        target,
        anchor: anchor.into(),
        asker: RefusedAsker {
            role_id: anchor.into(),
            title: "Asker".into(),
        },
        action: RefusedAction::Start,
        reason: RefusedReason::VendorLimitUnknown,
        account: account.into(),
        account_label: String::new(),
        reset_anchor: None,
        resets: None,
        at,
        reading: None,
        relieved: None,
        dismissed: None,
        notified: None,
        title: new_role.then(|| key.into()),
        intent: new_role.then(|| {
            serde_json::from_value::<Intent>(json!({
                "client": "claude_code", "cwd": {"kind": "project"}
            }))
            .unwrap()
        }),
        prompt: new_role.then(|| FIRST_PROMPT.into()),
        task: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_stop_after_relief_or_reset_gets_its_own_id_and_notification() {
    let scene = Scene::new(Asked::Start).await;
    let handle = store(&scene.case.core);
    let store = handle.lock().unwrap();
    let role = store
        .refused_target(&scene.case.project, "worker")
        .unwrap()
        .role
        .unwrap();
    let at = now();
    for (key, next_reset) in [("worker", None), ("fresh", Some(at + 1))] {
        let draft = |at| {
            fixture_refusal(
                &store,
                &scene.case.project,
                &role,
                key,
                &scene.case.own.id,
                at,
            )
        };
        let mut first = draft(at);
        first.resets = next_reset;
        first.reset_anchor = first.resets;
        let old_id = first.id.clone();
        assert!(store.record_refusal(first).unwrap());
        assert!(store.claim_refusal_notice(&old_id, at).unwrap());
        if next_reset.is_none() {
            let old = store.refused_start(&old_id).unwrap().unwrap();
            assert!(store.mark_refusal_relief(&old, at + 1).unwrap());
        }

        let mut next = draft(at + 2);
        // This is a nearby new reset, even though the old reset has passed.
        next.resets = next_reset.map(|reset| reset + 1_000);
        next.reset_anchor = next.resets;
        let expected = next.id.clone();
        assert!(store.record_refusal(next).unwrap());
        let row = store
            .refused_start(&expected)
            .unwrap()
            .expect("ADE1138 R1 B2: a new stop inherited the relieved or expired ID");
        assert!(store.refused_start(&old_id).unwrap().is_none());
        assert!(row.dismissed.is_none());
        assert!(
            store.claim_refusal_notice(&expected, at + 2).unwrap(),
            "a new stop inherited the notification"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_prospective_request_gets_a_new_id_but_only_one_notice_per_stop() {
    let scene = Scene::new(Asked::Start).await;
    let handle = store(&scene.case.core);
    let store = handle.lock().unwrap();
    let role = store
        .refused_target(&scene.case.project, "worker")
        .unwrap()
        .role
        .unwrap();
    let at = now();
    let draft = |at| {
        fixture_refusal(
            &store,
            &scene.case.project,
            &role,
            "fresh",
            &scene.case.own.id,
            at,
        )
    };
    let first = draft(at);
    let first_id = first.id.clone();
    assert!(store.record_refusal(first).unwrap());
    assert!(store.claim_refusal_notice(&first_id, at).unwrap());
    assert!(store.dismiss_refusal(&first_id, at).unwrap());
    let mut updated = draft(at + 1);
    updated.prompt = Some("Report the result up front.".into());
    let new_id = updated.id.clone();
    assert!(store.record_refusal(updated).unwrap());
    let row = store
        .refused_start(&new_id)
        .unwrap()
        .expect("ADE1138 R1 B2: changed prompt must replace the saved request ID");
    assert_eq!(
        row.notified,
        Some(at),
        "a prompt edit could repeat the notification"
    );
    assert!(
        row.dismissed.is_some(),
        "the same stop came back after Got it"
    );
    assert!(!store.claim_refusal_notice(&new_id, at + 1).unwrap());
    assert!(store.refused_start(&first_id).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_role_updates_and_replies_keep_refusals_for_a_capable_page() {
    let mut scene = Scene::new(Asked::Start).await;
    let (id, refusal_id) = {
        let handle = store(&scene.case.core);
        let mut store = handle.lock().unwrap();
        let template = store
            .roles(Some(&scene.case.project), false)
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        let mut role = template;
        role.id = Uuid::now_v7().to_string();
        role.key = "saved".into();
        role.title = "Saved".into();
        role.terminal_id = None;
        role.session = None;
        role.history.clear();
        role.state = AdapterRoleState::NeverStarted;
        store.apply(&[Change::PutRole(&role, now())]).unwrap();
        let mut refused = fixture_refusal(
            &store,
            &scene.case.project,
            &role.id,
            "saved",
            &scene.case.own.id,
            now(),
        );
        refused.resets = Some(now() + HOUR);
        refused.reset_anchor = refused.resets;
        let refusal_id = refused.id.clone();
        assert!(store.record_refusal(refused).unwrap());
        (json!(role.id), json!(refusal_id))
    };
    let mut events = page_of(&scene.case.core).await;
    let mut old = scene.case.core.owner().await;
    let subscribe = json!({"topics":["roles"]});
    let first = scene
        .page
        .req("role.list", json!({"project_id":scene.case.project}))
        .await;
    let current = ok(&first)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["id"] == id)
        .unwrap();
    assert_eq!(current["refused_starts"][0]["refusal_id"], refusal_id);
    ok(&events.req("events.subscribe", subscribe.clone()).await);
    ok(&old.req("events.subscribe", subscribe).await);

    let reply = scene
        .page
        .req(
            "role.set_profile",
            json!({"role_id":id,"answer_language":"ru"}),
        )
        .await;
    let role = subscribed_role(&mut events, &id, "ru").await;
    let old = subscribed_role(&mut old, &id, "ru").await;
    assert!(old.get("refused_starts").is_none());
    for role in [&role, &ok(&reply)["role"]] {
        assert_eq!(
            role["refused_starts"][0]["refusal_id"], refusal_id,
            "ADE1138 R1 B3: ordinary role projection lost a live refusal: {role}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relieved_running_refusal_does_not_become_a_ready_notice_after_exit() {
    let mut scene = Scene::new(Asked::Start).await;
    // Seed the exact persisted state between exit and the periodic refusal sweep.
    let ended_at = {
        let handle = store(&scene.case.core);
        let store = handle.lock().unwrap();
        let id = scene.worker.terminal()["id"].as_str().unwrap();
        let end = store
            .generations(Some(id))
            .unwrap()
            .into_iter()
            .find(|row| row.n == 1)
            .unwrap()
            .ended_at
            .unwrap();
        let role = store
            .refused_target(&scene.case.project, "worker")
            .unwrap()
            .role
            .unwrap();
        let mut refused = fixture_refusal(
            &store,
            &scene.case.project,
            &role,
            "worker",
            &scene.case.own.id,
            end - 2,
        );
        refused.action = RefusedAction::Relaunch;
        refused.resets = Some(end - 1);
        refused.reset_anchor = refused.resets;
        assert!(store.record_refusal(refused).unwrap());
        end
    };
    let tab = scene.tab().await;
    assert_eq!(tab["state"], "exited");
    assert!(
        lines_of(&tab).is_empty(),
        "ADE1138 R1 exit: reset before exit {ended_at} resurfaced: {tab}"
    );
    scene.case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_result_and_receipt_point_to_the_surviving_refusal() {
    let mut scene = Scene::new(Asked::Start).await;
    let (old, live) = {
        let handle = store(&scene.case.core);
        let store = handle.lock().unwrap();
        let role = store
            .refused_target(&scene.case.project, "worker")
            .unwrap()
            .role
            .unwrap();
        let at = now() + 10;
        let add = |key, at| {
            let refusal = fixture_refusal(
                &store,
                &scene.case.project,
                &role,
                key,
                &scene.case.own.id,
                at,
            );
            let id = refusal.id.clone();
            assert!(store.record_refusal(refusal).unwrap());
            json!(id)
        };
        let live = add("fresh", at - 1);
        let old = add("worker", at);
        (old, live)
    };
    assert_eq!(scene.tab().await["waits"]["id"], old);
    let op = Uuid::now_v7();
    let args = json!({"project_id":scene.case.project, "role":{"key":"worker","title":"worker"},
        "client":"claude_code", "account_id":scene.case.other.id, "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    let started = scene.page.mutation("agent.start", args, op).await;
    scene.case.launched();
    let saved = scene.page.req("operation.get", json!({"op_id":op})).await;
    let current = scene.tab().await;
    for tab in [
        &ok(&started)["terminal"],
        &ok(&saved)["operation"]["result"]["terminal"],
        &current,
    ] {
        assert_eq!(lines_of(tab).len(), 1, "{tab}");
        assert_eq!(lines_of(tab)[0]["refusal_id"], live, "{tab}");
        assert_eq!(
            tab["waits"]["id"], live,
            "ADE1138 R1 receipt: waits points to the ended refusal: {tab}"
        );
    }
    let stale = scene
        .page
        .req("agent.refused_start.get", json!({"refusal_id":old}))
        .await;
    assert_eq!(
        stale["error"]["code"], "not_found",
        "a stale notice must fail explicitly: {stale}"
    );
    let found = scene
        .page
        .req("agent.refused_start.get", json!({"refusal_id":live}))
        .await;
    assert_eq!(ok(&found)["start"]["refusal_id"], live);
    assert_eq!(ok(&found)["start"]["prompt"], FIRST_PROMPT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_prospective_role_preserves_sandbox_and_managed_mode() {
    let mut scene = Scene::new(Asked::Relaunch).await;
    scene.stands_at(Limit::UsedUp, now() + HOUR);
    let asker = scene.askers_tab().await;
    let handle = store(&scene.case.core);
    // The regular sandbox and managed package preflights run before the named-account gate.
    // Feed the capture/finalization seam a limit failure so the fixture needs neither.
    crate::ipc::dispatch::refused_starts::fixture_prospective_limit(
        &scene.case.core.service(),
        &handle,
        &asker,
        json!({
            "project_id": scene.case.project, "role":{"key":"isolated","title":"Isolated"},
            "client":"claude_code", "account_id":scene.case.own.id, "cwd":{"kind":"project"},
            "control":{"set":"worker"}, "prompt": FIRST_PROMPT, "sandbox":"worktree", "managed":true
        }),
        now() + HOUR,
    );
    let lines = lines_of(&scene.askers_tab().await);
    assert_eq!(lines.len(), 1);
    let start = new_role_start(&mut scene.page, &lines[0]).await;
    assert_eq!(
        start["sandbox"], "worktree",
        "ADE1138 R1 intent: the worktree restriction was lost"
    );
    assert_eq!(
        start["managed"], true,
        "ADE1138 R1 intent: managed mode was lost"
    );
    for (field, change) in [("sandbox", json!("off")), ("managed", json!(false))] {
        let mut variant = start.clone();
        variant[field] = change;
        let rejected = scene
            .page
            .mutation("agent.start", variant, Uuid::now_v7())
            .await;
        assert_eq!(
            rejected["error"]["details"]["reason"], "refused_start_changed",
            "{rejected}"
        );
        scene.case.nobody_launched();
    }
}
