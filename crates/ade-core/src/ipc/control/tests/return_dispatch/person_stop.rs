//! A person's stop holds the role and preserves the queued dispatch.
use super::super::account_plan::{
    Pair, SAFE_CLAUDE_MANAGED_SETTINGS, approve_claude_copy, assert_home, pack_git, verified_claude,
};
use super::*;
use crate::pty::lifecycle::roles::window_close::capture;

const HELD: &str = "stopped_by_person";
const BRIEF: &str = "Use the full count in the second report";

async fn stop_now(owner: &mut Client, role: &Value) {
    let mut args = stop(role);
    args["stop_now"] = json!(true);
    let result = mutate(owner, "agent.stop", args).await;
    assert_eq!(result["terminal"]["state"], "exited", "{result}");
}

fn resume(role: &Value, account: &str) -> Value {
    json!({
        "role_id":role["role"]["id"],
        "expect_generation":role["terminal"]["generation"],
        "session":"resume",
        "account_id":account,
        "expect_account_id":account,
        "wait_ms":1,
    })
}

async fn queued_work(
    core: &Core,
    owner: &mut Client,
    planner: &mut Planner,
) -> (ReturnedWork, Uuid) {
    let work = planner.returned_worker(core, owner, "worker").await;
    let id = Uuid::now_v7();
    let reply = work.queue(&mut planner.lead_client, id, BRIEF).await;
    assert_eq!(reply["queued_dispatch"]["attempt"], 2);
    (work, id)
}

async fn held(owner: &mut Client, task: &Value, id: Uuid) -> Value {
    let observed = tokio::time::timeout(BOUND, async {
        loop {
            let result = detail(owner, task).await;
            let item = queue_entry(&result, id);
            if matches!(item["reason"].as_str(), Some(HELD | "approval_pending"))
                || item["state"] != "queued"
            {
                break result;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the queue never observed the ended generation");
    let item = queue_entry(&observed, id);
    assert_eq!(
        item["reason"], HELD,
        "the person's stop must hold this dispatch: {item}"
    );
    assert_eq!(item["state"], "queued");
    assert_eq!(item["attempt"], 2);
    assert!(item.get("assignment_id").is_none());
    observed
}

fn no_launch(core: &Core) {
    assert!(
        core.launches.try_recv().is_err(),
        "a held role was launched"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_stop_before_the_next_look_keeps_the_same_dispatch() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    stop_now(&mut owner, &work.worker).await;

    let task = held(&mut owner, &work.task, id).await;
    assert_eq!(
        task["holder"]["holder"]["role_id"],
        planner.lead["role"]["id"]
    );
    no_launch(&core);

    mutate(
        &mut owner,
        "agent.relaunch",
        resume(&work.worker, &planner.account),
    )
    .await;
    let launch = core
        .launches
        .recv_timeout(BOUND)
        .expect("the person's resume");
    assert_resume(&work.launch, &launch, BRIEF);
    let task = settled(&mut owner, &work.task, id, "admitted").await;
    assert_eq!(work_assignments(&task).len(), 2);
    assert_eq!(queue_entry(&task, id)["attempt"], 2);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starting_held_work_delivers_the_brief_then_the_persons_message_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    stop_now(&mut owner, &work.worker).await;
    held(&mut owner, &work.task, id).await;
    let mut args = resume(&work.worker, &planner.account);
    let words = "Include the dates in the appendix";
    args["prompt"] = json!(words);
    mutate(&mut owner, "agent.relaunch", args).await;
    let launch = core
        .launches
        .recv_timeout(BOUND)
        .expect("the person's start");
    assert_resume(&work.launch, &launch, BRIEF);
    let prompt = launch.args.last().unwrap();
    assert_eq!(prompt.matches(BRIEF).count(), 1);
    assert_eq!(prompt.matches(words).count(), 1);
    assert!(prompt.find(BRIEF).unwrap() < prompt.find(words).unwrap());
    settled(&mut owner, &work.task, id, "admitted").await;
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_dispatcher_can_give_held_work_to_another_agent() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    let (other, _) = core
        .launch(
            &mut owner,
            &planner.project,
            &planner.account,
            "other",
            "worker",
        )
        .await;
    stop_now(&mut owner, &work.worker).await;
    held(&mut owner, &work.task, id).await;

    mutate(
        &mut planner.lead_client,
        "task.dispatch",
        dispatch(&work.task, &other, "work", BRIEF),
    )
    .await;
    let task = settled(&mut owner, &work.task, id, "superseded").await;
    assert_eq!(task["holder"]["holder"]["role_id"], other["role"]["id"]);
    assert_eq!(work_assignments(&task).len(), 2);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persons_stop_keeps_the_dispatch_held_across_core_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    stop_now(&mut owner, &work.worker).await;
    core.restart();
    let mut owner = core.owner().await;

    held(&mut owner, &work.task, id).await;
    no_launch(&core);
    mutate(
        &mut owner,
        "agent.relaunch",
        resume(&work.worker, &planner.account),
    )
    .await;
    let next = core
        .launches
        .recv_timeout(BOUND)
        .expect("the person's resume after restart");
    assert_resume(&work.launch, &next, BRIEF);
    settled(&mut owner, &work.task, id, "admitted").await;
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_captured_window_restore_cannot_count_as_the_persons_start() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (role, launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let _peer = claude_peer(&core, &launch, &role).await;
    let mut list = {
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        capture(&service.pty, &store).unwrap()
    };
    assert_eq!(list.roles.len(), 1);
    assert_eq!(
        list.roles[0].session.id.as_deref(),
        Some(launch.session.as_str())
    );
    stop_now(&mut owner, &role).await;
    // Replay the already captured close intent. Do not fabricate a held role or a resumable session.
    list.committed = true;
    core.db()
        .execute(
            "UPDATE window_close SET restore_list = ?1 WHERE singleton = 1",
            [serde_json::to_string(&list).unwrap()],
        )
        .unwrap();

    core.restart();
    let mut owner = core.owner().await;
    let roles = owner.req("role.list", json!({"project_id":project})).await;
    let roles = ok(&roles)["roles"].as_array().unwrap();
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0]["id"], role["role"]["id"]);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_person_can_approve_an_offer_to_start_this_held_role() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (mut work, id) = queued_work(&core, &mut owner, &mut planner).await;
    work.end_turn().await;
    let approval = pending_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    stop_now(&mut owner, &work.worker).await;
    // The prior offer is for this role and this dispatch. It stays pending until the person's yes.
    held(&mut owner, &work.task, id).await;
    no_launch(&core);
    let decision = decide_dispatch(&mut owner, &approval, "approve").await;
    assert_eq!(decision["state"], "approved");
    let next = core
        .launches
        .recv_timeout(BOUND)
        .expect("the person approved this role");
    assert_resume(&work.launch, &next, BRIEF);
    settled(&mut owner, &work.task, id, "admitted").await;
    no_launch(&core);
}

fn replacement(role: &Value, account: &str) -> Value {
    let mut args = resume(role, account);
    args["session"] = json!("new");
    args["handover"] = json!({"note":"skip","confirm":true});
    args
}

async fn agent_cannot_override_hold(road: &str) {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, pm) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let (role, launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let _peer = claude_peer(&core, &launch, &role).await;
    stop_now(&mut owner, &role).await;
    let (mut pm, _) = core.capability(&pm).await;
    let approvals = |project: &str| json!({"project_id":project});
    let before = owner
        .req("control.approval.list", approvals(&project))
        .await;
    let (op, args) = match road {
        "start" => (
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"worker","title":"worker"},
                "client":"claude_code","account_id":account,"cwd":{"kind":"project"},
                "control":{"set":"worker"}
            }),
        ),
        "promotion" => (
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"worker","title":"worker"},
                "control":{"set":"lead"}
            }),
        ),
        "handover" => {
            let args = replacement(&role, &account);
            ("agent.relaunch", args)
        }
        _ => ("agent.relaunch", resume(&role, &account)),
    };
    let result = pm.mutation(op, args, Uuid::now_v7()).await;
    if road == "handover" {
        assert_eq!(result["error"]["code"], "permission_denied", "{result}");
        assert_eq!(
            result["error"]["details"]["reason"], "owner_only",
            "{result}"
        );
    } else {
        assert_eq!(
            result["error"]["details"]["reason"], HELD,
            "an agent's {road} request cannot clear a person's stop: {result}"
        );
    }
    let after = owner
        .req("control.approval.list", approvals(&project))
        .await;
    assert_eq!(ok(&after)["approvals"], ok(&before)["approvals"]);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_start_of_a_held_role_is_refused_without_approval() {
    agent_cannot_override_hold("start").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_promotion_of_a_held_role_is_refused_without_approval() {
    agent_cannot_override_hold("promotion").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_relaunch_of_a_held_role_is_refused_without_approval() {
    agent_cannot_override_hold("relaunch").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_handover_of_a_held_role_is_refused_without_approval() {
    agent_cannot_override_hold("handover").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_waits_for_a_held_role_until_the_person_resumes_it() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    stop_now(&mut owner, &work.worker).await;

    // Subscribe after Stop so the role event must come from the new dispatch.
    let mut page = core.owner().await;
    page.keep_events();
    let subscribed = page
        .req(
            "events.subscribe",
            json!({"topics":["roles"],"project_id":planner.project}),
        )
        .await;
    let sub = &ok(&subscribed)["sub"];
    let role_id = &work.worker["role"]["id"];
    let id = Uuid::now_v7();
    let response = planner
        .lead_client
        .mutation(
            "task.dispatch",
            dispatch(&work.task, &work.worker, "work", BRIEF),
            id,
        )
        .await;
    let queued = ok(&response);
    assert!(queued.get("assignment_id").is_none());
    assert_eq!(queued["queued_dispatch"]["op_id"], id.to_string());
    assert_eq!(queued["queued_dispatch"]["attempt"], 2);
    assert_eq!(queued["queued_dispatch"]["reason"], HELD);

    // This reply follows the role event already published by task.dispatch.
    let listed = page
        .req("role.list", json!({"project_id":planner.project}))
        .await;
    let events = page.pending_events.as_ref().unwrap();
    assert!(
        events.iter().any(|event| {
            event["sub"] == *sub
                && event["name"] == "role.updated"
                && event["data"]["role"]["id"] == *role_id
        }),
        "dispatch to the held role must publish role.updated: {events:?}"
    );
    assert_eq!(
        ok(&listed)["held_work"],
        json!([{
            "project_id":planner.project,
            "role_id":role_id,
            "task":queued["task"]["key"],
        }])
    );
    drop(page);

    let letter = "Include the last row in the count";
    let sent = mutate(
        &mut planner.lead_client,
        "mail.send",
        json!({
            "project_id":planner.project,"task_id":work.task,
            "to":{"kind":"role","role_id":work.worker["role"]["id"]},"text":letter,
        }),
    )
    .await;
    assert_eq!(sent["message"]["delivery"]["state"], "queued");
    assert_eq!(sent["message"]["delivery"]["deliveries"], 0);
    core.restart();
    let mut owner = core.owner().await;
    held(&mut owner, &work.task, id).await;
    no_launch(&core);
    mutate(
        &mut owner,
        "agent.relaunch",
        resume(&work.worker, &planner.account),
    )
    .await;
    let next = core
        .launches
        .recv_timeout(BOUND)
        .expect("the first start after the letter");
    assert_resume(&work.launch, &next, BRIEF);
    let (mut receiver, welcome) = core.capability(&next).await;
    assert_eq!(welcome["principal"]["generation"], 2);
    let inbox = owner.req("mail.list", json!({
        "project_id":planner.project,"holder":{"kind":"role","role_id":work.worker["role"]["id"]}
    })).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message["id"] == sent["message"]["id"])
            .count(),
        1
    );
    let task = settled(&mut owner, &work.task, id, "admitted").await;
    let dispatch = queue_entry(&task, id);
    assert_eq!(dispatch["attempt"], 2);
    let assignments = work_assignments(&task);
    assert_eq!(assignments.len(), 2);
    let assignment = assignments
        .into_iter()
        .find(|entry| entry["id"] == dispatch["assignment_id"])
        .unwrap();
    let generations = assignment["generations"].as_array().unwrap();
    assert_eq!(generations.len(), 1);
    assert_eq!(generations[0]["generation"], 2);

    let inbox = receiver
        .req("mail.inbox", json!({"task_id":work.task}))
        .await;
    let delivered: Vec<_> = ok(&inbox)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["id"] == sent["message"]["id"])
        .collect();
    assert_eq!(delivered.len(), 1, "{inbox}");
    assert_eq!(delivered[0]["text"], letter);

    no_launch(&core);
}

fn saved_stop(core: &Core, work: &ReturnedWork) -> Option<String> {
    use rusqlite::OptionalExtension as _;
    core.db()
        .query_row(
            "SELECT operation_id FROM role_person_stops WHERE role_id = ?1",
            [work.worker["role"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

async fn delivered_after_verification(
    core: &Core,
    owner: &mut Client,
    work: &ReturnedWork,
    id: Uuid,
    launch: &Launch,
    generation: u64,
) {
    assert!(saved_stop(core, work).is_none());
    let task = settled(owner, &work.task, id, "admitted").await;
    let assignment = queue_entry(&task, id)["assignment_id"].clone();
    let assignments = work_assignments(&task);
    assert_eq!(assignments.len(), 2);
    let assigned = assignments
        .into_iter()
        .find(|entry| entry["id"] == assignment)
        .unwrap();
    let generations = assigned["generations"].as_array().unwrap();
    assert_eq!(generations.len(), 1);
    assert_eq!(generations[0]["generation"], generation);

    let (mut receiver, _) = core.capability(launch).await;
    let query = json!({"task_id":work.task});
    let inbox = receiver.req("mail.inbox", query.clone()).await;
    let messages: Vec<_> = ok(&inbox)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(BRIEF))
        })
        .collect();
    assert_eq!(messages.len(), 1, "{inbox}");
    ok(&receiver
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await);
    let inbox = receiver.req("mail.inbox", query).await;
    assert!(
        ok(&inbox)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|message| !message["text"]
                .as_str()
                .is_some_and(|text| text.contains(BRIEF))),
        "{inbox}"
    );
    no_launch(core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_handover_releases_held_work_once_after_the_successor_verifies() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut planner = Planner::with_account(
        &core,
        &mut owner,
        pair.project.clone(),
        pair.first.id.clone(),
    )
    .await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    stop_now(&mut owner, &work.worker).await;
    let stopped = saved_stop(&core, &work).expect("the person's stop");
    held(&mut owner, &work.task, id).await;

    let args = replacement(&work.worker, &pair.second.id);
    let confirm_args = |preview: &Value| {
        let handover = &preview["handover"];
        assert_eq!(handover["phase"], "confirming", "{preview}");
        json!({"role_id":work.worker["role"]["id"], "handover_id":handover["id"],
            "action":"start", "pack_sha256":handover["pack_sha256"]})
    };
    let preview = mutate(&mut owner, "agent.relaunch", args.clone()).await;
    let obsolete = confirm_args(&preview);
    assert_eq!(saved_stop(&core, &work).as_deref(), Some(stopped.as_str()));
    no_launch(&core);

    stop_now(&mut owner, &work.worker).await;
    let later_stop = saved_stop(&core, &work).expect("the later Stop");
    assert_ne!(later_stop, stopped);
    let refused = owner
        .mutation("agent.handover_confirm", obsolete, Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "not_confirming",
        "{refused}"
    );
    held(&mut owner, &work.task, id).await;
    assert_eq!(
        saved_stop(&core, &work).as_deref(),
        Some(later_stop.as_str())
    );
    no_launch(&core);

    let preview = mutate(&mut owner, "agent.relaunch", args).await;
    let confirm = confirm_args(&preview);
    let mut person = core.owner().await;
    let confirming =
        tokio::spawn(async move { mutate(&mut person, "agent.handover_confirm", confirm).await });
    let launch = core
        .launches
        .recv_timeout(BOUND)
        .expect("the handover successor");
    assert_home(&launch, &pair.second);
    let confirmed = confirming.await.unwrap();
    assert_eq!(confirmed["handover"]["phase"], "done", "{confirmed}");

    struct DispatchPause(Arc<crate::pty::tests_hook::Gate>);

    impl Drop for DispatchPause {
        fn drop(&mut self) {
            self.0.open();
        }
    }

    let dispatch = DispatchPause(core.service().pty.park_held_dispatch(&id.to_string()));
    assert!(
        dispatch.0.parks_within(BOUND),
        "the queue pass for {id} did not read the hold"
    );
    held(&mut owner, &work.task, id).await;
    assert_eq!(
        saved_stop(&core, &work).as_deref(),
        Some(later_stop.as_str())
    );
    let terminal = json!({"id":work.worker["terminal"]["id"], "generation":2});
    let _peer = verified_claude(&core, &terminal, &launch, false).await;
    assert!(saved_stop(&core, &work).is_none());
    drop(dispatch);

    delivered_after_verification(&core, &mut owner, &work, id, &launch, 2).await;
    let task = detail(&mut owner, &work.task).await;
    let entry = queue_entry(&task, id);
    assert_eq!(entry["attempt"], 2);
    let notice = settlement_notice(&mut owner, &planner, id).await;
    assert_eq!(notice["result"], "admitted");
    assert_eq!(notice["assignment_id"], entry["assignment_id"]);
}

/// How many letters to the role carry the brief.
async fn briefs_sent_on(owner: &mut Client, project: &str, role: &Value) -> usize {
    let holder = json!({"kind":"role", "role_id":role["role"]["id"]});
    let mail = owner
        .req("mail.list", json!({"project_id":project, "holder":holder}))
        .await;
    let letters = ok(&mail)["messages"].as_array().unwrap();
    let carries = |letter: &&Value| {
        letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BRIEF))
    };
    letters.iter().filter(carries).count()
}

/// ADE-1247: a review by the maker of the work waits for a reviewer that a person stopped, and
/// the person's handover lifts the stop with a successor that did not take the review. The review
/// needs the person's yes and a letter asks nobody, so it is no letter to the busy successor: it
/// stays queued, and no longer as held by the person. Once the successor stands idle the queue's
/// own start asks, and after the yes that start brings the brief, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_review_by_the_same_maker_is_no_letter_after_a_lifted_stop_before_the_yes() {
    const WHY: &str = "No other maker has an account here";
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut planner = Planner::with_account(
        &core,
        &mut owner,
        pair.project.clone(),
        pair.first.id.clone(),
    )
    .await;
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    let (reviewer, first) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "reader",
            "reviewer",
        )
        .await;
    let _session = claude_peer(&core, &first, &reviewer).await;
    let careful = json!({"step":"careful","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
    (core.db())
        .execute("UPDATE projects SET strictness = ?1", [careful.to_string()])
        .unwrap();
    stop_now(&mut owner, &reviewer).await;

    let id = Uuid::now_v7();
    let mut review = dispatch(&work.task, &reviewer, "review", BRIEF);
    review["same_maker"] = json!({"why":WHY});
    let lead = &mut planner.lead_client;
    let response = lead.mutation("task.dispatch", review, id).await;
    let queued = &ok(&response)["queued_dispatch"];
    assert_eq!(queued["op_id"], id.to_string(), "{response}");
    assert_eq!(queued["reason"], HELD, "{response}");
    no_launch(&core);

    // The person hands the reviewer over to the other account. The successor takes the pack and
    // not the review, and its verified start lifts the stop.
    let preview = mutate(
        &mut owner,
        "agent.relaunch",
        replacement(&reviewer, &pair.second.id),
    )
    .await;
    let handover = &preview["handover"];
    assert_eq!(handover["phase"], "confirming", "{preview}");
    let confirm = json!({"role_id":reviewer["role"]["id"], "handover_id":handover["id"],
        "action":"start", "pack_sha256":handover["pack_sha256"]});
    let mut person = core.owner().await;
    let confirming =
        tokio::spawn(async move { mutate(&mut person, "agent.handover_confirm", confirm).await });
    let successor = core
        .launches
        .recv_timeout(BOUND)
        .expect("the handover successor");
    assert_home(&successor, &pair.second);
    assert!(
        !successor.args.iter().any(|arg| arg.contains(BRIEF)),
        "the successor took the review before the yes: {:?}",
        successor.args
    );
    let confirmed = confirming.await.unwrap();
    assert_eq!(confirmed["handover"]["phase"], "done", "{confirmed}");
    let mut again = reviewer.clone();
    again["terminal"]["generation"] = json!(2);
    let mut peer = verified_claude(&core, &again["terminal"], &successor, false).await;
    let reads = json!({"prompt":"Read the handover"});
    let session = &successor.session;
    hook(&mut peer, &again, session, "UserPromptSubmit", reads).await;

    // Several looks of the queue, which comes by twice a second.
    let began = std::time::Instant::now();
    while began.elapsed() < Duration::from_millis(2000) {
        let task = detail(&mut owner, &work.task).await;
        let entry = queue_entry(&task, id);
        assert_eq!(
            entry["state"], "queued",
            "the review went out as a letter after the lifted stop, before the yes: {entry}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let task = detail(&mut owner, &work.task).await;
    let entry = queue_entry(&task, id);
    assert!(
        entry["reason"].is_null(),
        "the review is shown as held by a stop that is gone: {entry}"
    );
    assert!(entry.get("assignment_id").is_none(), "{entry}");
    assert_eq!(task["same_maker"], json!([]), "{task}");
    assert_eq!(
        briefs_sent_on(&mut owner, &pair.project, &reviewer).await,
        0,
        "a letter before the yes"
    );
    no_launch(&core);

    // The successor ends its turn and stands idle. The queue's start of it asks the person.
    end_turn(&mut peer, &again, &successor).await;
    let lead = planner.lead["role"]["id"].clone();
    let card = pending_dispatch(&mut owner, &pair.project, &work.task, &lead).await;
    no_launch(&core);
    assert_eq!(
        briefs_sent_on(&mut owner, &pair.project, &reviewer).await,
        0,
        "a letter before the yes"
    );
    let cards = owner
        .req("control.approval.list", json!({"project_id":pair.project}))
        .await;
    let cards = ok(&cards)["approvals"].as_array().unwrap();
    let asked = cards.iter().find(|one| one["id"] == card).unwrap();
    let reasons = asked["reasons"].as_array().unwrap();
    assert!(reasons.contains(&json!("strictness")), "{asked}");
    assert_eq!(asked["subject"]["same_maker"]["why"], WHY, "{asked}");
    let decided = decide_dispatch(&mut owner, &card, "approve").await;
    assert_eq!(decided["state"], "approved", "{decided}");
    let resumed = core
        .launches
        .recv_timeout(BOUND)
        .expect("the review never started the reviewer after the yes");
    assert_resume(&successor, &resumed, BRIEF);
    assert_home(&resumed, &pair.second);
    let task = settled(&mut owner, &work.task, id, "admitted").await;
    let reviews = task["assignments"].as_array().unwrap().iter();
    assert_eq!(
        reviews.filter(|one| one["purpose"] == "review").count(),
        1,
        "{task}"
    );
    assert_eq!(task["same_maker"][0]["why"], WHY, "{task}");
    let (mut reader, _) = core.capability(&resumed).await;
    let inbox = reader.req("mail.inbox", json!({"task_id":work.task})).await;
    let letters = ok(&inbox)["messages"].as_array().unwrap();
    assert!(
        letters.iter().all(|letter| !letter["text"]
            .as_str()
            .is_some_and(|text| text.contains(BRIEF))),
        "the brief came as a letter too: {inbox}"
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_start_releases_held_work_once_after_verified_rollback() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "move_confirm_ms = 5000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let mut planner = Planner::with_account(
        &core,
        &mut owner,
        pair.project.clone(),
        pair.first.id.clone(),
    )
    .await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    stop_now(&mut owner, &work.worker).await;
    let stopped = saved_stop(&core, &work).expect("the person's stop");
    held(&mut owner, &work.task, id).await;

    struct VerificationPause(Arc<crate::pty::tests_hook::Gate>);

    impl Drop for VerificationPause {
        fn drop(&mut self) {
            self.0.open();
        }
    }

    let terminal_id = work.worker["terminal"]["id"].as_str().unwrap();
    let verification = VerificationPause(core.service().pty.park_check_of(terminal_id));
    let mut person = core.owner().await;
    let args = resume(&work.worker, &pair.second.id);
    let press_id = Uuid::now_v7();
    let pressed =
        tokio::spawn(async move { person.mutation("agent.relaunch", args, press_id).await });
    let target = core
        .launches
        .recv_timeout(BOUND)
        .expect("the start on the requested account");
    assert_home(&target, &pair.second);
    assert_eq!(target.session, work.launch.session);
    assert_eq!(saved_stop(&core, &work).as_deref(), Some(stopped.as_str()));
    assert!(
        verification.0.parks_within(BOUND),
        "the target did not reach verification"
    );
    let tree = crate::pty::tests_hook::tree(&core.service().pty, terminal_id);
    assert_eq!(tree.identity().pid, target.pid);
    assert!(core.machine.identity_of(target.pid).is_some());
    tree.signal(ade_platform::Signal::Kill)
        .expect("kill the target generation");
    assert!(core.machine.identity_of(target.pid).is_none());
    let rollback_check = VerificationPause(core.service().pty.park_check_of(terminal_id));
    drop(verification);
    let rollback = core
        .launches
        .recv_timeout(BOUND)
        .expect("the rollback to the original account");
    assert_home(&rollback, &pair.first);
    assert_eq!(rollback.session, work.launch.session);
    held(&mut owner, &work.task, id).await;
    assert_eq!(saved_stop(&core, &work).as_deref(), Some(stopped.as_str()));
    let mut page = core.owner().await;
    let subscribed = page
        .req("events.subscribe", json!({"topics":["roles","operations"]}))
        .await;
    let sub = &ok(&subscribed)["sub"];
    let role_id = &work.worker["role"]["id"];
    let terminal = json!({"id":work.worker["terminal"]["id"], "generation":3});
    let _peer = verified_claude(&core, &terminal, &rollback, true).await;
    // Consume the verification event while the rollback still cannot clear the hold.
    tokio::time::timeout(BOUND, async {
        loop {
            let event = page.read().await;
            if event["sub"] == *sub
                && event["name"] == "role.updated"
                && event["data"]["role"]["id"] == *role_id
                && event["data"]["role"]["session"]["verification"] == "verified"
            {
                break;
            }
        }
    })
    .await
    .expect("the page sees the verified old-home role");
    assert_eq!(saved_stop(&core, &work).as_deref(), Some(stopped.as_str()));
    page.keep_events();
    drop(rollback_check);
    let result = pressed.await.unwrap();
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(
        result["error"]["details"]["outcome"], "rolled_back",
        "{result}"
    );
    let roles = page
        .req("role.list", json!({"project_id":planner.project}))
        .await;
    let events = page.pending_events.as_ref().unwrap();
    let settled = events
        .iter()
        .position(|event| {
            event["sub"] == *sub
                && event["name"] == "operation.updated"
                && event["data"]["operation"]["op_id"] == press_id.to_string()
                && event["data"]["operation"]["state"] == "failed"
        })
        .expect("the page sees the rolled-back receipt");
    assert!(
        events.iter().skip(settled + 1).any(|event| {
            event["sub"] == *sub
                && event["name"] == "role.updated"
                && event["data"]["role"]["id"] == *role_id
        }),
        "the completed rollback must publish the released role: {events:?}"
    );
    assert!(ok(&roles).get("held_work").is_none(), "{roles}");
    delivered_after_verification(&core, &mut owner, &work, id, &rollback, 3).await;
}

async fn hold_letters(owner: &mut Client, planner: &Planner, id: Uuid) -> Vec<Value> {
    let inbox = owner.req("mail.list", json!({
        "project_id":planner.project,"holder":{"kind":"role","role_id":planner.lead["role"]["id"]}
    })).await;
    ok(&inbox)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| {
            message["notice"]["queued_dispatch_id"] == id.to_string()
                && message["notice"]["result"] == HELD
        })
        .cloned()
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_tells_the_dispatcher_once_even_after_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    stop_now(&mut owner, &work.worker).await;
    // The first queue outcome also proves the watcher has looked since Stop.
    let looked = tokio::time::timeout(BOUND, async {
        loop {
            let task = detail(&mut owner, &work.task).await;
            let entry = queue_entry(&task, id);
            if entry["reason"] != "author_running" {
                break task;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the queued dispatch never observed Stop");
    let mut letters = hold_letters(&mut owner, &planner, id).await;
    assert_eq!(
        letters.len(),
        1,
        "the dispatcher must get one hold letter: {looked}"
    );
    let text = letters[0]["text"].as_str().unwrap();
    assert!(
        text.contains("stopped") && text.contains("another agent"),
        "{text}"
    );
    core.restart();
    let mut owner = core.owner().await;
    held(&mut owner, &work.task, id).await;
    assert_eq!(letters[0]["delivery"]["reach"], "on_read");
    let mut after = hold_letters(&mut owner, &planner, id).await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["delivery"]["reach"], "stopped");
    for letter in letters.iter_mut().chain(&mut after) {
        letter["delivery"].as_object_mut().unwrap().remove("reach");
    }
    assert_eq!(after, letters);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_move_cannot_clear_the_role_stop_that_survives_reboot() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    let path = core.root.path().join("another-account");
    fs::create_dir_all(&path).unwrap();
    let account = mutate(
        &mut owner,
        "account.register",
        json!({
            "client":"claude_code","kind":"subscription","path":path,
        }),
    )
    .await;
    stop_now(&mut owner, &work.worker).await;
    let movement = owner
        .mutation(
            "account.move",
            json!({
                "terminal_id":work.worker["terminal"]["id"],
                "expect_generation":work.worker["terminal"]["generation"],
                "to_account_id":account["account"]["id"],
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        movement["ok"], false,
        "an account move started a held role: {movement}"
    );
    no_launch(&core);
    core.restart();
    let mut owner = core.owner().await;
    held(&mut owner, &work.task, id).await;
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_round_waits_when_a_person_stops_its_reviewer() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (reviewer, launch) = core
        .launch(
            &mut owner,
            &planner.project,
            &planner.account,
            "reviewer",
            "reviewer",
        )
        .await;
    let mut reviewer_hook = claude_peer(&core, &launch, &reviewer).await;
    let (mut reader, _) = core.capability(&launch).await;
    let policy = owner
        .req("task.policy.get", json!({"project_id":planner.project}))
        .await;
    let mut policy = ok(&policy)["policy"].clone();
    policy["independence"] = json!("role");
    ok(&owner
        .req(
            "task.policy.set",
            json!({"project_id":planner.project,"policy":policy}),
        )
        .await);

    let mut work = planner.returned_worker(&core, &mut owner, "worker").await;
    let first = detail(&mut owner, &work.task).await;
    mutate(
        &mut planner.lead_client,
        "task.dispatch",
        dispatch(&work.task, &reviewer, "review", "Read the first count"),
    )
    .await;
    mutate(
        &mut reader,
        "review.submit",
        json!({
            "task_id":work.task,"of":{"kind":"report","report_id":first["report_id"]},
            "verdict":"changes",
            "findings":[{"severity":"blocking","trigger":"observed","text":"Fix the count"}],
            "report":"The first count needs work",
        }),
    )
    .await;

    work.queue(&mut planner.lead_client, Uuid::now_v7(), BRIEF)
        .await;
    work.end_turn().await;
    approve_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    let resumed = core
        .launches
        .recv_timeout(BOUND)
        .expect("the worker's second attempt");
    assert_resume(&work.launch, &resumed, BRIEF);
    let (mut worker, _) = core.capability(&resumed).await;
    let fixed = mutate(
        &mut worker,
        "task.return",
        json!({
            "task_id":work.task,"result":"ready","summary":"Fixed","report":"Second count",
        }),
    )
    .await;
    ok(&planner.lead_client.req("review.resolve", json!({
        "task_id":work.task,"finding":"F1.1","action":"fixed","ref":fixed["task"]["report_id"],
    })).await);

    let id = Uuid::now_v7();
    let response = planner
        .lead_client
        .mutation(
            "task.dispatch",
            dispatch(&work.task, &reviewer, "review", "Read the count again"),
            id,
        )
        .await;
    let queued = &ok(&response)["queued_dispatch"];
    assert_eq!(queued["attempt"], 2, "{response}");
    let stopped = mutate(&mut owner, "agent.stop", stop(&reviewer)).await;
    assert_eq!(stopped["outcome"], "pending");
    end_turn(&mut reviewer_hook, &reviewer, &launch).await;
    held(&mut owner, &work.task, id).await;
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_lists_its_held_roles_once_and_start_all_admits_their_work() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let outside = core.project("other-team");
    let (_, outside_launch) = core
        .launch(&mut owner, &outside, &planner.account, "outside", "worker")
        .await;
    let (first, first_id) = queued_work(&core, &mut owner, &mut planner).await;
    let second = planner.returned_worker(&core, &mut owner, "second").await;
    let second_id = Uuid::now_v7();
    second
        .queue(&mut planner.lead_client, second_id, BRIEF)
        .await;
    // Proposed project batch operations. Exercise one command, as the project button will.
    let result = owner
        .mutation(
            "project.agents.stop_all",
            json!({"project_id":planner.project}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        result["ok"], true,
        "the project must accept Stop all: {result}"
    );
    let rows = result["result"]["held_projects"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "one waiting row for the project: {rows:?}");
    assert_eq!(rows[0]["project_id"], planner.project);
    let roles = rows[0]["role_ids"].as_array().unwrap();
    assert_eq!(roles.len(), 2);
    assert!(roles.contains(&first.worker["role"]["id"]));
    assert!(roles.contains(&second.worker["role"]["id"]));
    let (_, welcome) = core.capability(&outside_launch).await;
    assert_eq!(welcome["principal"]["generation"], 1);
    held(&mut owner, &first.task, first_id).await;
    held(&mut owner, &second.task, second_id).await;
    no_launch(&core);

    mutate(
        &mut owner,
        "project.agents.start_all",
        json!({"project_id":planner.project}),
    )
    .await;
    settled(&mut owner, &first.task, first_id, "admitted").await;
    settled(&mut owner, &second.task, second_id, "admitted").await;
    for role in [&first, &second] {
        let task = detail(&mut owner, &role.task).await;
        assert_eq!(work_assignments(&task).len(), 2);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_start_of_another_agent_wins_while_stop_all_waits_on_the_first() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = planner.returned_worker(&core, &mut owner, "later").await;
    stop_now(&mut owner, &work.worker).await;
    let mut other = core.owner().await;
    let batch = Uuid::now_v7();
    let project = planner.project.clone();
    struct Pause(Arc<crate::pty::tests_hook::Gate>);
    impl Drop for Pause {
        fn drop(&mut self) {
            self.0.open();
        }
    }
    let first = Pause(
        core.service()
            .pty
            .park_attempt_of(planner.pm["role"]["id"].as_str().unwrap()),
    );
    let stop = tokio::spawn(async move {
        other
            .mutation(
                "project.agents.stop_all",
                json!({"project_id":project}),
                batch,
            )
            .await
    });
    assert!(first.0.parks_within(BOUND));
    assert_eq!(saved_stop(&core, &work), Some(batch.to_string()));
    mutate(
        &mut owner,
        "agent.relaunch",
        resume(&work.worker, &planner.account),
    )
    .await;
    let launch = core.launches.recv_timeout(BOUND).expect("the later Start");
    assert_eq!(saved_stop(&core, &work), None);
    drop(first);
    let reply = stop.await.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["failures"], json!([]), "{reply}");
    let (_, welcome) = core.capability(&launch).await;
    assert_eq!(welcome["principal"]["generation"], 2);
    assert_eq!(saved_stop(&core, &work), None);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_reports_a_still_running_agent_and_removes_only_its_own_hold() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let live = planner.returned_worker(&core, &mut owner, "live").await;
    let down = planner.returned_worker(&core, &mut owner, "down").await;
    stop_now(&mut owner, &down.worker).await;
    let id = live.worker["role"]["id"].as_str().unwrap();
    let batch = Uuid::now_v7();
    // Keep the batch admission, fail just this child's stop before it touches the process.
    core.db()
        .execute_batch(&format!(
            "CREATE TRIGGER refuse_live_stop BEFORE INSERT ON role_person_stops
         WHEN NEW.role_id = '{id}' AND NEW.operation_id <> '{batch}'
         BEGIN SELECT RAISE(ABORT, 'child stop failed'); END;"
        ))
        .unwrap();
    let reply = owner
        .mutation(
            "project.agents.stop_all",
            json!({"project_id":planner.project}),
            batch,
        )
        .await;
    assert_eq!(reply["ok"], true, "{reply}");
    let failures = reply["result"]["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{reply}");
    assert_eq!(failures[0]["role_id"], id);
    let (_, welcome) = core.capability(&live.launch).await;
    assert_eq!(welcome["principal"]["generation"], 1);
    assert!(saved_stop(&core, &down).is_some());
    assert_eq!(saved_stop(&core, &live), None);
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quitting_with_stop_without_return_keeps_queued_work_held() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (work, id) = queued_work(&core, &mut owner, &mut planner).await;
    let result = owner
        .mutation(
            "core.prepare_window_close",
            json!({"restore":false}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        result["ok"], true,
        "quit with Stop without return must be an explicit intent: {result}"
    );
    core.restart();
    let mut owner = core.owner().await;
    held(&mut owner, &work.task, id).await;
    no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_natural_end_queues_approval_for_the_reassigned_lead() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (mut work, id) = queued_work(&core, &mut owner, &mut planner).await;
    let (next_lead, _) = core
        .launch(
            &mut owner,
            &planner.project,
            &planner.account,
            "next-lead",
            "lead",
        )
        .await;
    mutate(
        &mut owner,
        "task.reassign",
        json!({
            "project_id":planner.project, "task_ids":[work.task],
            "from":{"kind":"role","role_id":planner.lead["role"]["id"]},
            "to":{"kind":"role","role_id":next_lead["role"]["id"]},
        }),
    )
    .await;

    work.end_turn().await;
    approve_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &next_lead["role"]["id"],
    )
    .await;
    let resumed = core.launches.recv_timeout(BOUND).expect("approved launch");
    assert_resume(&work.launch, &resumed, BRIEF);
    let task = settled(&mut owner, &work.task, id, "admitted").await;
    let dispatch = queue_entry(&task, id);
    assert_eq!(dispatch["dispatcher"]["role_id"], next_lead["role"]["id"]);
    assert_eq!(dispatch["attempt"], 2);
    let assignments = work_assignments(&task);
    assert_eq!(assignments.len(), 2);
    let assigned = assignments
        .iter()
        .find(|assignment| assignment["id"] == dispatch["assignment_id"])
        .unwrap();
    let generations = assigned["generations"].as_array().unwrap();
    assert_eq!(generations.len(), 1);
    assert_eq!(generations[0]["generation"], 2);
    no_launch(&core);
}

/// ADE-1188. The page uses the role ID to coalesce the dispatch and the queued letter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dispatch_and_a_letter_after_stop_share_the_same_work_deadline() {
    let core = Core::start(FakeContainment::Cgroup);
    drop(core.owner().await);
    let features = [FEATURES, &["unread_wait", "read_waiting_mail"]].concat();
    let (mut owner, _) = core.hello(core.owner_pid, None, &features).await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    stop_now(&mut owner, &work.worker).await;
    let role = &work.worker["role"]["id"];
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let (_, stopped) = shared
        .lock()
        .unwrap()
        .person_stop(role.as_str().unwrap())
        .unwrap()
        .unwrap();
    let messages = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.stage == Stage::Core("notifications.owner_idle_unread"))
            .count()
    };
    let before = messages();
    let id = Uuid::now_v7();
    let response = planner
        .lead_client
        .mutation(
            "task.dispatch",
            dispatch(&work.task, &work.worker, "work", BRIEF),
            id,
        )
        .await;
    let queued = ok(&response);
    assert!(queued.get("assignment_id").is_none());
    assert_eq!(queued["queued_dispatch"]["op_id"], id.to_string());
    assert_eq!(queued["queued_dispatch"]["attempt"], 2);
    assert_eq!(queued["queued_dispatch"]["reason"], HELD);
    let sent = mutate(&mut planner.lead_client,"mail.send",
        json!({"project_id":planner.project,"task_id":work.task,"to":{"kind":"role","role_id":role},"text":"Read the build result."})).await;
    assert_eq!(sent["message"]["delivery"]["state"], "queued");
    let roles = owner
        .req("role.list", json!({"project_id":planner.project}))
        .await;
    assert_eq!(
        ok(&roles)["held_work"],
        json!([{"project_id":planner.project,"role_id":role,"task":queued["task"]["key"]}])
    );
    let listed = owner.req("terminal.list", json!({})).await;
    let rows = ok(&listed)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tab| tab["agent"]["role_id"] == *role)
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]["mail_work_after"],
        crate::supervisor::timestamp(stopped + 60_000),
        "the dispatch and letter share one work deadline: {rows:?}"
    );
    assert_eq!(rows[0]["state"], "exited");
    assert!(rows[0]["waits"].is_null());
    assert_eq!(messages(), before);
    assert!(matches!(
        core.launches.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_stop_approval_pauses_after_an_internal_failure_before_starting_once() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_retry_ms = 500\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let (mut work, id) = queued_work(&core, &mut owner, &mut planner).await;
    work.end_turn().await;
    let approval = pending_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    stop_now(&mut owner, &work.worker).await;
    held(&mut owner, &work.task, id).await;
    no_launch(&core);

    let fault = crate::pty::lifecycle::fail_dispatch_launch(id, false);
    let decision = decide_dispatch(&mut owner, &approval, "approve").await;
    assert_eq!(decision["state"], "approved");
    let failed = super::internal::Parked::after(fault);
    let waiting = held(&mut owner, &work.task, id).await;
    assert!(queue_entry(&waiting, id).get("error").is_none());
    assert!(saved_stop(&core, &work).is_some());
    drop(failed);

    let two_wakes = Duration::from_millis(1_100);
    assert!(
        matches!(
            core.launches.recv_timeout(two_wakes),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "the approved dispatch retried before its pause"
    );
    let next = core.launches.recv_timeout(BOUND).expect("the paused retry");
    assert_resume(&work.launch, &next, BRIEF);
    let task = settled(&mut owner, &work.task, id, "admitted").await;
    assert_eq!(work_assignments(&task).len(), 2);
    assert_eq!(
        settlement_notice(&mut owner, &planner, id).await["result"],
        "admitted"
    );
    assert!(matches!(
        core.launches.recv_timeout(two_wakes),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
}
