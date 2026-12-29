//! A person's stop holds the role and preserves the queued dispatch.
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
            let mut args = resume(&role, &account);
            args["handover"] = json!({"note":"skip","confirm":true});
            ("agent.relaunch", args)
        }
        _ => ("agent.relaunch", resume(&role, &account)),
    };
    let result = pm.mutation(op, args, Uuid::now_v7()).await;
    assert_eq!(
        result["error"]["details"]["reason"], HELD,
        "an agent's {road} request cannot clear a person's stop: {result}"
    );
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
    let letters = hold_letters(&mut owner, &planner, id).await;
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
    assert_eq!(hold_letters(&mut owner, &planner, id).await, letters);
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
