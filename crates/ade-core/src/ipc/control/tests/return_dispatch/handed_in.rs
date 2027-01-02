//! A stopped worker or reviewer says what it handed in (ADE-1208, tasks.md 2.8).
use super::super::account_plan::{
    Pair, SAFE_CLAUDE_MANAGED_SETTINGS, approve_claude_copy, assert_home, verified_claude,
};
use super::*;

const AGAIN: &str = "Count the rows again";

fn start() -> Core {
    Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS)
}

/// The tab of this role as the window reads it.
async fn tab(owner: &mut Client, role: &Value) -> Value {
    let list = owner.req("terminal.list", json!({})).await;
    ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == role["terminal"]["id"])
        .unwrap()
        .clone()
}

/// The same role and tab with a later generation.
fn later(role: &Value, generation: u64) -> Value {
    json!({
        "role": role["role"],
        "terminal": {"id": role["terminal"]["id"], "generation": generation},
    })
}

async fn ended(owner: &mut Client, role: &Value) {
    let reply = owner
        .req(
            "terminal.wait",
            json!({
                "watch":[{"terminal_id":role["terminal"]["id"],
                          "generation":role["terminal"]["generation"]}],
                "until":["ended"], "wait_ms":5000,
            }),
        )
        .await;
    assert_eq!(ok(&reply)["met"][0]["condition"], "ended", "{reply}");
}

/// A worker that handed in a report as ready and was stopped for it.
async fn finished(core: &Core, owner: &mut Client, planner: &mut Planner) -> ReturnedWork {
    let mut work = planner.returned_worker(core, owner, "worker").await;
    work.end_turn().await;
    ended(owner, &work.worker).await;
    work
}

async fn owner_stop(owner: &mut Client, role: &Value) -> Value {
    let mut args = stop(role);
    args["stop_now"] = json!(true);
    let result = mutate(owner, "agent.stop", args).await;
    assert_eq!(result["terminal"]["state"], "exited", "{result}");
    result["terminal"].clone()
}

/// Takes the person's stop off the record, so that a case can tell what else hides a hand-in.
fn forget_person_stop(core: &Core, role: &Value) {
    core.db()
        .execute(
            "DELETE FROM role_person_stops WHERE role_id = ?1",
            [role["role"]["id"].as_str()],
        )
        .unwrap();
}

fn last_assignment<'a>(task: &'a Value, purpose: &str) -> &'a Value {
    task["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|assignment| assignment["purpose"] == purpose)
        .unwrap()
}

/// What the tab says after `task.return`: the time is the assignment's end.
fn returned(task: &Value, purpose: &str, result: &str, round: u64) -> Value {
    let at = &last_assignment(task, purpose)["end"]["at"];
    json!({"purpose":purpose, "result":result, "round":round, "at":at})
}

/// A role beside the planner's, with its hooks and its own control connection.
struct Hired {
    role: Value,
    launch: Launch,
    hook: Client,
    client: Client,
}

impl Hired {
    async fn start(
        core: &Core,
        owner: &mut Client,
        planner: &Planner,
        key: &str,
        set: &str,
    ) -> Self {
        let (role, launch) = core
            .launch(owner, &planner.project, &planner.account, key, set)
            .await;
        let hook = claude_peer(core, &launch, &role).await;
        let (client, _) = core.capability(&launch).await;
        Self {
            role,
            launch,
            hook,
            client,
        }
    }

    async fn stops(&mut self, owner: &mut Client) {
        end_turn(&mut self.hook, &self.role, &self.launch).await;
        ended(owner, &self.role).await;
    }
}

/// A new task that the lead holds and has given to this role for work.
async fn given(planner: &mut Planner, role: &Value, title: &str) -> Value {
    let created = mutate(
        &mut planner.pm_client,
        "task.create",
        json!({"project_id":planner.project,"kind":"research","title":title}),
    )
    .await;
    let task = created["task"]["id"].clone();
    mutate(
        &mut planner.pm_client,
        "task.dispatch",
        dispatch(&task, &planner.lead, "lead", "Coordinate the report"),
    )
    .await;
    mutate(
        &mut planner.lead_client,
        "task.dispatch",
        dispatch(&task, role, "work", "Write the report"),
    )
    .await;
    task
}

async fn any_reviewer_of_the_same_maker(owner: &mut Client, project: &str) {
    let policy = owner
        .req("task.policy.get", json!({"project_id":project}))
        .await;
    let mut policy = ok(&policy)["policy"].clone();
    policy["independence"] = json!("role");
    ok(&owner
        .req(
            "task.policy.set",
            json!({"project_id":project,"policy":policy}),
        )
        .await);
}

/// The lead gives the finished worker its next attempt, and adehq resumes it.
async fn given_again(
    core: &Core,
    owner: &mut Client,
    planner: &mut Planner,
    work: &ReturnedWork,
) -> (Value, Launch) {
    let id = Uuid::now_v7();
    work.queue(&mut planner.lead_client, id, AGAIN).await;
    approve_dispatch(
        owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    settled(owner, &work.task, id, "admitted").await;
    (later(&work.worker, 2), launch)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approving_and_a_refusing_review_are_named_after_the_stop() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    any_reviewer_of_the_same_maker(&mut owner, &planner.project).await;
    let finding = json!([{"severity":"blocking","trigger":"observed","text":"Fix the count"}]);
    for (key, verdict, findings) in [
        ("approving", "approve", json!([])),
        ("refusing", "changes", finding),
    ] {
        let work = planner
            .returned_worker(&core, &mut owner, &format!("{key}-author"))
            .await;
        let report = detail(&mut owner, &work.task).await["report_id"].clone();
        let mut reviewer = Hired::start(&core, &mut owner, &planner, key, "reviewer").await;
        mutate(
            &mut planner.lead_client,
            "task.dispatch",
            dispatch(&work.task, &reviewer.role, "review", "Read the count"),
        )
        .await;
        mutate(
            &mut reviewer.client,
            "review.submit",
            json!({
                "task_id":work.task, "of":{"kind":"report","report_id":report},
                "verdict":verdict, "findings":findings, "report":"Read",
            }),
        )
        .await;
        reviewer.stops(&mut owner).await;
        let task = detail(&mut owner, &work.task).await;
        let at = &last_assignment(&task, "review")["end"]["at"];
        assert_eq!(
            tab(&mut owner, &reviewer.role).await["handed_in"],
            json!({"purpose":"review", "verdict":verdict, "round":1, "at":at})
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ready_a_blocked_and_a_declined_return_are_named() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    any_reviewer_of_the_same_maker(&mut owner, &planner.project).await;

    let work = finished(&core, &mut owner, &mut planner).await;
    let task = detail(&mut owner, &work.task).await;
    assert_eq!(
        tab(&mut owner, &work.worker).await["handed_in"],
        returned(&task, "work", "ready", 1)
    );

    for (key, result) in [("stuck", "blocked"), ("misplaced", "declined")] {
        let mut worker = Hired::start(&core, &mut owner, &planner, key, "worker").await;
        let task = given(&mut planner, &worker.role, key).await;
        mutate(
            &mut worker.client,
            "task.return",
            json!({"task_id":task,"result":result,"summary":"Not done"}),
        )
        .await;
        worker.stops(&mut owner).await;
        let task = detail(&mut owner, &task).await;
        assert_eq!(
            tab(&mut owner, &worker.role).await["handed_in"],
            returned(&task, "work", result, 1)
        );
    }

    let mut reviewer = Hired::start(&core, &mut owner, &planner, "reviewer", "reviewer").await;
    let author = planner.returned_worker(&core, &mut owner, "author").await;
    mutate(
        &mut planner.lead_client,
        "task.dispatch",
        dispatch(&author.task, &reviewer.role, "review", "Read the count"),
    )
    .await;
    mutate(
        &mut reviewer.client,
        "task.return",
        json!({"task_id":author.task,"result":"declined","summary":"Not mine to review"}),
    )
    .await;
    reviewer.stops(&mut owner).await;
    let task = detail(&mut owner, &author.task).await;
    assert_eq!(
        tab(&mut owner, &reviewer.role).await["handed_in"],
        returned(&task, "review", "declined", 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standing_worker_and_a_lead_have_no_handed_in() {
    let core = start();
    let mut owner = core.owner().await;
    // The record as the import writes it (import.md, Standing role records).
    core.db()
        .execute_batch(
            r#"CREATE TRIGGER imported_role AFTER INSERT ON roles WHEN NEW.key = 'design' BEGIN
                 UPDATE roles SET standing = '{"area":"design","reason":"router"}'
                 WHERE id = NEW.id;
               END"#,
        )
        .unwrap();
    let mut planner = Planner::start(&core, &mut owner).await;
    let mut design = planner.returned_worker(&core, &mut owner, "design").await;
    design.end_turn().await;
    owner_stop(&mut owner, &design.worker).await;
    forget_person_stop(&core, &design.worker);
    let standing = tab(&mut owner, &design.worker).await;
    assert_eq!(standing["state"], "exited", "{standing}");
    assert!(standing.get("handed_in").is_none(), "{standing}");

    let lead = planner.lead.clone();
    mutate(
        &mut planner.lead_client,
        "task.return",
        json!({"task_id":design.task,"result":"blocked","summary":"Needs a decision"}),
    )
    .await;
    owner_stop(&mut owner, &lead).await;
    forget_person_stop(&core, &lead);
    let led = tab(&mut owner, &lead).await;
    assert_eq!(led["state"], "exited", "{led}");
    assert!(led.get("handed_in").is_none(), "{led}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_and_a_lost_terminal_have_no_handed_in() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let mut work = planner.returned_worker(&core, &mut owner, "worker").await;
    let running = tab(&mut owner, &work.worker).await;
    assert_eq!(running["state"], "running", "{running}");
    assert!(running.get("handed_in").is_none(), "{running}");

    work.end_turn().await;
    ended(&mut owner, &work.worker).await;
    let stopped = tab(&mut owner, &work.worker).await;
    assert_eq!(stopped["handed_in"]["result"], "ready", "{stopped}");

    core.db()
        .execute(
            "UPDATE terminals SET state = 'lost' WHERE id = ?1",
            [work.worker["terminal"]["id"].as_str()],
        )
        .unwrap();
    let lost = tab(&mut owner, &work.worker).await;
    assert_eq!(lost["state"], "lost", "{lost}");
    assert!(lost.get("handed_in").is_none(), "{lost}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_exit_has_no_handed_in() {
    const SIGNAL: &str = r#"{"kind":"unix_signal","signal":9,"name":null,"core_dumped":false}"#;
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    for (reason, status, named) in [
        ("spawn_failed", None, false),
        ("core_crash", None, false),
        ("exited", Some(r#"{"kind":"unix_code","code":1}"#), false),
        ("exited", Some(SIGNAL), false),
        ("exited", Some(r#"{"kind":"windows_code","code":1}"#), false),
        ("exited", Some(r#"{"kind":"unix_code","code":0}"#), true),
        ("exited", Some(r#"{"kind":"unknown"}"#), true),
        ("closed", Some(SIGNAL), true),
        ("core_stop", None, true),
        ("reboot", None, true),
    ] {
        core.db()
            .execute(
                "UPDATE generations SET end_reason = ?2, exit_status = ?3
                 WHERE terminal_id = ?1 AND n = 1",
                params![work.worker["terminal"]["id"].as_str(), reason, status],
            )
            .unwrap();
        let tab = tab(&mut owner, &work.worker).await;
        assert_eq!(
            tab.get("handed_in").is_some(),
            named,
            "{reason} {status:?}: {tab}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_assignment_that_was_withdrawn_hides_the_hand_in() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    let (resumed, _) = given_again(&core, &mut owner, &mut planner, &work).await;
    let task = detail(&mut owner, &work.task).await;
    let next = last_assignment(&task, "work")["id"].clone();
    mutate(
        &mut planner.lead_client,
        "task.recall",
        json!({"assignment_id":next,"why":"Not needed after all"}),
    )
    .await;
    owner_stop(&mut owner, &resumed).await;
    forget_person_stop(&core, &resumed);
    let tab = tab(&mut owner, &resumed).await;
    assert_eq!(tab["state"], "exited", "{tab}");
    assert!(tab.get("handed_in").is_none(), "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_generation_that_stops_has_no_handed_in() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    mutate(
        &mut owner,
        "agent.relaunch",
        json!({
            "role_id":work.worker["role"]["id"],
            "expect_generation":1,
            "session":"resume",
            "account_id":planner.account,
            "expect_account_id":planner.account,
            "wait_ms":1,
        }),
    )
    .await;
    core.launches.recv_timeout(BOUND).unwrap();
    let resumed = later(&work.worker, 2);
    owner_stop(&mut owner, &resumed).await;
    forget_person_stop(&core, &resumed);
    let tab = tab(&mut owner, &resumed).await;
    assert_eq!(tab["generation"], 2, "{tab}");
    assert!(tab.get("handed_in").is_none(), "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_hides_the_hand_in() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    // Stopped while it still ran, after its return.
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    let answer = owner_stop(&mut owner, &work.worker).await;
    assert!(answer.get("handed_in").is_none(), "{answer}");
    let stopped = tab(&mut owner, &work.worker).await;
    assert!(stopped.get("handed_in").is_none(), "{stopped}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_close_tells_the_open_tab_that_the_hand_in_can_return() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    owner_stop(&mut owner, &planner.pm).await;
    owner_stop(&mut owner, &planner.lead).await;
    let original = tab(&mut owner, &work.worker).await["handed_in"].clone();
    assert_eq!(original["result"], "ready", "{original}");
    let mut page = core.owner().await;
    page.keep_events();
    ok(&page
        .req("events.subscribe", json!({"topics":["terminals"]}))
        .await);

    let closed = owner
        .mutation(
            "core.prepare_window_close",
            json!({"restore":false}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&closed)["stopped"], json!([]), "{closed}");
    let events = told(&mut page, &work.worker).await;
    assert_eq!(
        last_update(&events)["handed_in"]["person_stop"],
        true,
        "{events:?}"
    );

    ok(&owner.req("core.cancel_window_close", json!({})).await);
    let events = told(&mut page, &work.worker).await;
    assert_eq!(last_update(&events)["handed_in"], original, "{events:?}");
    assert_eq!(tab(&mut owner, &work.worker).await["handed_in"], original);
}

/// A close without restore records a person's stop on every role with a tab. Here the worker had
/// exited before it, so the stop stopped nothing of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_without_restore_after_the_exit_keeps_the_hand_in() {
    let mut core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    // The close has nothing to stop, so it does not wait for an agent to come to rest.
    owner_stop(&mut owner, &planner.pm).await;
    owner_stop(&mut owner, &planner.lead).await;
    let mut expected = tab(&mut owner, &work.worker).await["handed_in"].clone();
    assert_eq!(expected["result"], "ready", "{expected}");

    let closed = owner
        .mutation(
            "core.prepare_window_close",
            json!({"restore":false}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&closed)["stopped"], json!([]), "{closed}");
    core.restart();
    let mut owner = core.owner().await;

    // The mark holds the role's queue, so the tab no longer promises another start.
    expected["person_stop"] = json!(true);
    assert_eq!(tab(&mut owner, &work.worker).await["handed_in"], expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_next_assignment_hides_the_hand_in() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    let (resumed, _) = given_again(&core, &mut owner, &mut planner, &work).await;
    owner_stop(&mut owner, &resumed).await;
    forget_person_stop(&core, &resumed);
    let tab = tab(&mut owner, &resumed).await;
    assert_eq!(tab["state"], "exited", "{tab}");
    assert!(tab.get("handed_in").is_none(), "{tab}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_dispatch_is_marked_and_its_admission_clears_the_field() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    let id = Uuid::now_v7();
    work.queue(&mut planner.lead_client, id, AGAIN).await;
    let waiting = tab(&mut owner, &work.worker).await;
    assert_eq!(waiting["handed_in"]["dispatch_queued"], true, "{waiting}");

    approve_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    settled(&mut owner, &work.task, id, "admitted").await;
    let resumed = later(&work.worker, 2);
    let running = tab(&mut owner, &resumed).await;
    assert!(running.get("handed_in").is_none(), "{running}");

    // The second hand-in of this role carries the second attempt. The first peer left an empty
    // history, which the resumed client would not have.
    fs::remove_file(transcript(&work.launch)).unwrap();
    let mut hook = verified_claude(&core, &resumed["terminal"], &launch, true).await;
    let (mut client, _) = core.capability(&launch).await;
    mutate(
        &mut client,
        "task.return",
        json!({"task_id":work.task,"result":"ready","summary":"Again","report":"Second count"}),
    )
    .await;
    end_turn(&mut hook, &resumed, &launch).await;
    ended(&mut owner, &resumed).await;
    let task = detail(&mut owner, &work.task).await;
    assert_eq!(
        tab(&mut owner, &resumed).await["handed_in"],
        returned(&task, "work", "ready", 2)
    );
}

/// What this subscriber has been told about the role's tab since it last looked.
async fn told(page: &mut Client, role: &Value) -> Vec<Value> {
    // The reply follows every event that was published before the request.
    ok(&page.req("core.status", json!({})).await);
    let id = &role["terminal"]["id"];
    page.pending_events
        .as_mut()
        .unwrap()
        .drain(..)
        .filter(|event| {
            event["data"]["terminal"]["id"] == *id || event["data"]["terminal_id"] == *id
        })
        .collect()
}

fn last_update(events: &[Value]) -> &Value {
    &events
        .iter()
        .rfind(|event| event["name"] == "terminal.updated")
        .unwrap_or_else(|| panic!("no terminal.updated in {events:?}"))["data"]["terminal"]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_updated_follows_the_exit_and_each_change() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let mut work = planner.returned_worker(&core, &mut owner, "worker").await;
    let mut page = core.owner().await;
    page.keep_events();
    ok(&page
        .req("events.subscribe", json!({"topics":["terminals"]}))
        .await);
    work.end_turn().await;
    ended(&mut owner, &work.worker).await;

    // The tab says it before the exit is announced, so no view shows a plain stop in between.
    let events = told(&mut page, &work.worker).await;
    let said = events.iter().position(|event| {
        event["name"] == "terminal.updated" && event["data"]["terminal"]["state"] == "exited"
    });
    let exit = events
        .iter()
        .position(|event| event["name"] == "terminal.exited");
    assert!(said.is_some() && said < exit, "{events:?}");
    assert!(
        events
            .iter()
            .filter(|event| event["data"]["terminal"]["state"] == "exited")
            .all(|event| event["data"]["terminal"]["handed_in"]["result"] == "ready"),
        "{events:?}"
    );

    work.queue(&mut planner.lead_client, Uuid::now_v7(), AGAIN)
        .await;
    let events = told(&mut page, &work.worker).await;
    assert_eq!(
        last_update(&events)["handed_in"]["dispatch_queued"],
        true,
        "{events:?}"
    );

    owner_stop(&mut owner, &work.worker).await;
    let events = told(&mut page, &work.worker).await;
    assert_eq!(
        last_update(&events)["handed_in"]["person_stop"],
        true,
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_without_agents_gets_no_handed_in() {
    let core = start();
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = finished(&core, &mut owner, &mut planner).await;
    let (mut bare, _) = core.hello(core.owner_pid, None, &["tasks"]).await;
    bare.keep_events();
    ok(&bare
        .req("events.subscribe", json!({"topics":["terminals"]}))
        .await);
    let listed = tab(&mut bare, &work.worker).await;
    assert!(listed.get("handed_in").is_none(), "{listed}");

    work.queue(&mut planner.lead_client, Uuid::now_v7(), AGAIN)
        .await;
    let events = told(&mut bare, &work.worker).await;
    assert!(
        last_update(&events).get("handed_in").is_none(),
        "{events:?}"
    );
}

fn adapter_binding(core: &Core, terminal: &Value) -> Value {
    let binding: String = core
        .db()
        .query_row(
            "SELECT json_extract(launch, '$.adapter.binding') FROM generations
             WHERE terminal_id = ?1 AND n = ?2",
            params![terminal["id"].as_str(), terminal["generation"].as_i64()],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&binding).unwrap()
}

async fn until(what: &str, mut state: impl FnMut() -> bool) {
    tokio::time::timeout(BOUND, async {
        while !state() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {what}"));
}

/// The closing words of the turn, after the hand-in, can reach the account's limit. The stop of the
/// hand-in then waits, and a person can move the agent before it. The moved agent is a later
/// generation of which the finished assignment knows nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_move_before_the_stop_leaves_the_later_generation_unnamed() {
    let core = start();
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
    // A move needs a resumable history. Let the first start report name that history
    // before handing the worker its assignment.
    let (worker, launch) = core
        .launch(
            &mut owner,
            &planner.project,
            &planner.account,
            "worker",
            "worker",
        )
        .await;
    let terminal = worker["terminal"].clone();
    let session = launch.session.clone();
    let mut peer = verified_claude(&core, &terminal, &launch, false).await;
    let (mut client, _) = core.capability(&launch).await;
    let task = given(&mut planner, &worker, "worker").await;
    mutate(
        &mut client,
        "task.return",
        json!({"task_id":task,"result":"ready","summary":"Ready","report":"Initial report"}),
    )
    .await;

    hook(
        &mut peer,
        &worker,
        &session,
        "StopFailure",
        json!({"error":"rate_limit"}),
    )
    .await;
    until("limit prompt", || {
        adapter_binding(&core, &terminal)["state"] == "at_limit"
    })
    .await;
    let window = json!({"used_percentage":100, "resets_at":(now() + 3_600_000) / 1000});
    let payload = json!({"session_id":session, "rate_limits":{"five_hour":window}});
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len()
    }}))
    .await;
    until("full window", || {
        adapter_binding(&core, &terminal)["limit"]["kind"] == "usage_limit"
    })
    .await;
    hook(
        &mut peer,
        &worker,
        &session,
        "Notification",
        json!({"notification_type":"idle_prompt"}),
    )
    .await;
    until("idle prompt", || {
        !adapter_binding(&core, &terminal)["idle_confirmed_at"].is_null()
    })
    .await;
    assert_eq!(tab(&mut owner, &worker).await["state"], "running");

    let moved = owner
        .mutation(
            "account.move",
            json!({
                "terminal_id":terminal["id"], "expect_generation":1,
                "to_account_id":pair.second.id,
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&moved)["move"]["trigger"], "manual", "{moved}");
    let destination = core.launches.recv_timeout(BOUND).unwrap();
    assert_home(&destination, &pair.second);
    let resumed = later(&worker, 2);
    let _peer = verified_claude(&core, &resumed["terminal"], &destination, true).await;
    until("settled move", || {
        core.db()
            .query_row(
                "SELECT count(*) FROM account_moves WHERE terminal_id = ?1 AND state = 'done'",
                [terminal["id"].as_str()],
                |row| row.get::<_, u32>(0),
            )
            .unwrap()
            == 1
    })
    .await;
    let running = tab(&mut owner, &resumed).await;
    assert_eq!(running["state"], "running", "{running}");
    assert!(running.get("handed_in").is_none(), "{running}");

    owner_stop(&mut owner, &resumed).await;
    forget_person_stop(&core, &resumed);
    let stopped = tab(&mut owner, &resumed).await;
    assert_eq!(stopped["generation"], 2, "{stopped}");
    assert!(stopped.get("handed_in").is_none(), "{stopped}");
}
