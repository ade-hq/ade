use super::*;

mod handed_in;
mod internal;
mod person_stop;
mod same_maker;

pub(super) async fn mutate(client: &mut Client, op: &str, args: Value) -> Value {
    let response = client.mutation(op, args, Uuid::now_v7()).await;
    assert_eq!(response["ok"], true, "{op}: {response}");
    response["result"].clone()
}

pub(super) fn dispatch(task_id: &Value, target: &Value, purpose: &str, note: &str) -> Value {
    json!({
        "task_id": task_id,
        "to": {"kind":"role", "role_id": target["role"]["id"]},
        "purpose": purpose,
        "note": note,
    })
}

async fn hook(peer: &mut Client, role: &Value, session: &str, event: &str, extra: Value) {
    let mut payload = extra;
    payload["session_id"] = json!(session);
    payload["hook_event_name"] = json!(event);
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":role["terminal"]["id"], "generation":role["terminal"]["generation"],
        "source":"claude_hook", "event":event, "payload":payload, "truncated":false,
        "payload_bytes":payload.to_string().len()
    }}))
    .await;
}

fn transcript(launch: &Launch) -> PathBuf {
    let home = PathBuf::from(launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
    home.join("projects")
        .join("team-fixture")
        .join(format!("{}.jsonl", launch.session))
}

async fn claude_peer(core: &Core, launch: &Launch, role: &Value) -> Client {
    let transcript = transcript(launch);
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, b"").unwrap();
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    peer.send(&report(role, &launch.session, &transcript)).await;
    reason(
        &peer.req("core.status", json!({})).await,
        "capability_required",
    );
    peer
}

async fn end_turn(peer: &mut Client, role: &Value, launch: &Launch) {
    hook(peer, role, &launch.session, "Stop", json!({})).await;
    hook(
        peer,
        role,
        &launch.session,
        "Notification",
        json!({"notification_type":"idle_prompt"}),
    )
    .await;
}

async fn pending_dispatch(
    owner: &mut Client,
    project: &str,
    task: &Value,
    dispatcher: &Value,
) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let list = owner
                .req("control.approval.list", json!({"project_id":project}))
                .await;
            let detail = owner
                .req("task.get", json!({"task":{"task_id":task}}))
                .await;
            let task = &ok(&detail)["task"];
            let queue = task["queued_dispatches"].as_array().unwrap();
            let waiting = queue
                .iter()
                .find(|item| item["state"] == "queued" && item["reason"] == "approval_pending");
            assert!(
                queue.iter().any(|item| item["state"] == "queued"),
                "{queue:?}"
            );
            let card = ok(&list)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["state"] == "pending" && item["op"] == "task.dispatch");
            if let (Some(waiting), Some(card)) = (waiting, card) {
                assert_eq!(&card["requester"]["role_id"], dispatcher);
                assert!(waiting.get("assignment_id").is_none());
                assert_eq!(&task["holder"]["holder"]["role_id"], dispatcher);
                break card["id"].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("queued dispatch never requested approval")
}

async fn decide_dispatch(owner: &mut Client, approval: &Value, decision: &str) -> Value {
    let decided = owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval,"decision":decision}),
        )
        .await;
    ok(&decided)["approval"].clone()
}

pub(super) async fn approve_dispatch(
    owner: &mut Client,
    project: &str,
    task: &Value,
    dispatcher: &Value,
) {
    let approval = pending_dispatch(owner, project, task, dispatcher).await;
    assert_eq!(
        decide_dispatch(owner, &approval, "approve").await["state"],
        "approved"
    );
}

fn assert_resume(first: &Launch, resumed: &Launch, brief: &str) {
    assert_eq!(first.session, resumed.session);
    assert_ne!(first.pid, resumed.pid);
    assert!(
        resumed
            .args
            .windows(2)
            .any(|args| args[0] == "--resume" && args[1] == first.session)
    );
    assert!(resumed.args.last().unwrap().contains(brief));
}

struct Planner {
    project: String,
    account: String,
    pm: Value,
    lead: Value,
    pm_client: Client,
    lead_client: Client,
}

impl Planner {
    async fn start(core: &Core, owner: &mut Client) -> Self {
        let project = core.project("team");
        let account = core.account(owner).await;
        Self::with_account(core, owner, project, account).await
    }

    async fn with_account(
        core: &Core,
        owner: &mut Client,
        project: String,
        account: String,
    ) -> Self {
        let (pm, pm_launch) = core.launch(owner, &project, &account, "pm", "pm").await;
        let (lead, lead_launch) = core.launch(owner, &project, &account, "lead", "lead").await;
        let (pm_client, _) = core.capability(&pm_launch).await;
        let (lead_client, _) = core.capability(&lead_launch).await;
        Self {
            project,
            account,
            pm,
            lead,
            pm_client,
            lead_client,
        }
    }

    async fn returned_worker(
        &mut self,
        core: &Core,
        owner: &mut Client,
        key: &str,
    ) -> ReturnedWork {
        let (worker, launch) = core
            .launch(owner, &self.project, &self.account, key, "worker")
            .await;
        let hook = claude_peer(core, &launch, &worker).await;
        let (mut client, _) = core.capability(&launch).await;
        let result = mutate(
            &mut self.pm_client,
            "task.create",
            json!({"project_id":self.project,"kind":"research","title":key}),
        )
        .await;
        let task = result["task"]["id"].clone();
        mutate(
            &mut self.pm_client,
            "task.dispatch",
            dispatch(&task, &self.lead, "lead", "Coordinate the report"),
        )
        .await;
        mutate(
            &mut self.lead_client,
            "task.dispatch",
            dispatch(&task, &worker, "work", "Write the report"),
        )
        .await;
        mutate(
            &mut client,
            "task.return",
            json!({"task_id":task,"result":"ready","summary":"Ready","report":"Initial report"}),
        )
        .await;
        ReturnedWork {
            task,
            worker,
            launch,
            hook,
        }
    }
}

struct ReturnedWork {
    task: Value,
    worker: Value,
    launch: Launch,
    hook: Client,
}

impl ReturnedWork {
    async fn queue(&self, lead: &mut Client, op_id: Uuid, brief: &str) -> Value {
        let response = lead
            .mutation(
                "task.dispatch",
                dispatch(&self.task, &self.worker, "work", brief),
                op_id,
            )
            .await;
        let result = ok(&response);
        assert!(result.get("assignment_id").is_none());
        assert_eq!(result["queued_dispatch"]["op_id"], op_id.to_string());
        assert_eq!(result["queued_dispatch"]["reason"], "author_running");
        result.clone()
    }

    async fn end_turn(&mut self) {
        end_turn(&mut self.hook, &self.worker, &self.launch).await;
    }
}

async fn detail(owner: &mut Client, task: &Value) -> Value {
    ok(&owner
        .req("task.get", json!({"task":{"task_id":task}}))
        .await)["task"]
        .clone()
}

fn queue_entry(task: &Value, op_id: Uuid) -> &Value {
    task["queued_dispatches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["op_id"] == op_id.to_string())
        .unwrap()
}

pub(super) async fn settled(owner: &mut Client, task: &Value, op_id: Uuid, state: &str) -> Value {
    tokio::time::timeout(BOUND, async {
        loop {
            let task = detail(owner, task).await;
            let entry = queue_entry(&task, op_id);
            if entry["state"] == state {
                return task;
            }
            assert_eq!(entry["state"], "queued", "{entry}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("dispatch {op_id} never became {state}"))
}

async fn settlement_notice(owner: &mut Client, planner: &Planner, op_id: Uuid) -> Value {
    let result = owner.req("mail.list", json!({
        "project_id":planner.project, "holder":{"kind":"role","role_id":planner.lead["role"]["id"]},
    })).await;
    let notices: Vec<_> = ok(&result)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message.get("notice"))
        .filter(|notice| {
            notice["event"] == "dispatch_settled"
                && notice["queued_dispatch_id"] == op_id.to_string()
        })
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    notices[0].clone()
}

fn work_assignments(task: &Value) -> Vec<&Value> {
    task["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|assignment| assignment["purpose"] == "work")
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deliberate_close_preserves_queued_resume_and_reasks_after_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    let op_id = Uuid::now_v7();
    let brief = "Use the second count after restart";
    work.queue(&mut planner.lead_client, op_id, brief).await;
    for role in [&planner.pm, &planner.lead] {
        mutate(&mut owner, "agent.stop", stop(role)).await;
    }
    let stopped = mutate(&mut owner, "core.prepare_window_close", json!({})).await;
    assert_eq!(stopped["failures"], json!([]));
    let roles = stopped["stopped"].as_array().unwrap();
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0]["role_id"], work.worker["role"]["id"]);
    assert_eq!(roles[0]["interrupted"], false);

    core.restart();
    let mut owner = core.owner().await;
    let first = pending_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    assert!(
        core.launches.try_recv().is_err(),
        "launched before approval"
    );
    assert_eq!(
        work_assignments(&detail(&mut owner, &work.task).await).len(),
        1
    );

    let stopped = mutate(&mut owner, "core.prepare_window_close", json!({})).await;
    assert_eq!(stopped["failures"], json!([]));
    assert_eq!(stopped["stopped"], json!([]));
    core.restart();
    let mut owner = core.owner().await;
    let second = pending_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    assert_ne!(first, second);
    assert!(
        core.launches.try_recv().is_err(),
        "launched before renewed approval"
    );
    assert_eq!(
        decide_dispatch(&mut owner, &second, "approve").await["state"],
        "approved"
    );
    let resumed = core.launches.recv_timeout(BOUND).expect("approved launch");
    assert_resume(&work.launch, &resumed, brief);
    let (_, welcome) = core.capability(&resumed).await;
    assert_eq!(welcome["principal"]["generation"], 2);
    let task = settled(&mut owner, &work.task, op_id, "admitted").await;
    let assignment = &queue_entry(&task, op_id)["assignment_id"];
    let assigned = work_assignments(&task);
    assert_eq!(assigned.len(), 2);
    let admitted = assigned
        .into_iter()
        .find(|entry| &entry["id"] == assignment)
        .unwrap();
    assert_eq!(admitted["generations"].as_array().unwrap().len(), 1);
    assert_eq!(admitted["generations"][0]["generation"], 2);
    let notice = settlement_notice(&mut owner, &planner, op_id).await;
    assert_eq!(notice["assignment_id"], *assignment);
    assert_eq!(notice["result"], "admitted");

    core.restart();
    let mut owner = core.owner().await;
    let task = detail(&mut owner, &work.task).await;
    assert_eq!(&queue_entry(&task, op_id)["assignment_id"], assignment);
    assert_eq!(work_assignments(&task).len(), 2);
    assert_eq!(settlement_notice(&mut owner, &planner, op_id).await, notice);
    assert!(
        core.launches.try_recv().is_err(),
        "restarted an admitted dispatch"
    );
    for launch in [&work.launch, &resumed] {
        assert_eq!(
            launch
                .input_bytes
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_close_sends_no_escape_to_a_returned_worker_still_in_its_turn() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let mut work = planner.returned_worker(&core, &mut owner, "worker").await;
    for role in [&planner.pm, &planner.lead] {
        mutate(&mut owner, "agent.stop", stop(role)).await;
    }
    hook(
        &mut work.hook,
        &work.worker,
        &work.launch.session,
        "UserPromptSubmit",
        json!({"prompt":"The vendor has another turn"}),
    )
    .await;
    reason(
        &work.hook.req("core.status", json!({})).await,
        "capability_required",
    );
    let result = mutate(&mut owner, "core.prepare_window_close", json!({})).await;
    assert_eq!(result["stopped"], json!([]));
    let failures = result["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0]["role_id"], work.worker["role"]["id"]);
    assert_eq!(failures[0]["reason"], "not_idle");
    assert_eq!(failures[0]["interrupted"], false);
    assert_eq!(
        work.launch
            .input_bytes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

/// A designer the import made a standing role returns its first task (ADE-554). A worker is
/// stopped then, and the designer keeps running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standing_worker_keeps_running_after_it_returns_a_task() {
    let core = Core::start(FakeContainment::Cgroup);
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
    let mut worker = planner.returned_worker(&core, &mut owner, "worker").await;
    design.end_turn().await;
    worker.end_turn().await;
    let count = |sql: &str, work: &ReturnedWork| -> u32 {
        core.db()
            .query_row(sql, [work.worker["terminal"]["id"].as_str()], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let running = "SELECT count(*) FROM terminals WHERE id = ?1 AND state = 'running'";
    tokio::time::timeout(BOUND, async {
        while count(running, &worker) > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the worker was never stopped after its return");
    assert_eq!(count(running, &design), 1);
    let stops = "SELECT count(*) FROM task_return_stops WHERE terminal_id = ?1";
    assert_eq!(count(stops, &design), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn denied_expired_and_unresumable_dispatches_notify_the_dispatcher_once() {
    let core = Core::start_with_config(FakeContainment::Cgroup, "approval_pending_ms = 2000\n");
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    for (key, code, reason) in [
        ("denied", "approval_invalid", "denied"),
        ("expired", "approval_invalid", "expired"),
        ("missing", "not_resumable", "missing"),
    ] {
        let mut work = planner.returned_worker(&core, &mut owner, key).await;
        let op_id = Uuid::now_v7();
        let reply = work
            .queue(&mut planner.lead_client, op_id, "Run the second attempt")
            .await;
        if key == "missing" {
            fs::remove_file(transcript(&work.launch)).unwrap();
        }
        work.end_turn().await;
        if key == "denied" {
            let approval = pending_dispatch(
                &mut owner,
                &planner.project,
                &work.task,
                &planner.lead["role"]["id"],
            )
            .await;
            assert_eq!(
                decide_dispatch(&mut owner, &approval, "deny").await["state"],
                "denied"
            );
        }
        let task = settled(&mut owner, &work.task, op_id, "refused").await;
        assert_eq!(
            task["holder"]["holder"]["role_id"],
            planner.lead["role"]["id"]
        );
        assert_eq!(work_assignments(&task).len(), 1);
        let error = &queue_entry(&task, op_id)["error"];
        assert_eq!(error["code"], code);
        assert_eq!(error["details"]["reason"], reason);
        assert_eq!(
            work.queue(&mut planner.lead_client, op_id, "Run the second attempt")
                .await,
            reply
        );
        let notice = settlement_notice(&mut owner, &planner, op_id).await;
        assert_eq!(notice["result"], "refused");
        assert_eq!(&notice["error"], error);
        assert!(
            core.launches.try_recv().is_err(),
            "refused dispatch started a process"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recall_close_removal_and_replacement_settle_the_original_dispatch() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    for key in ["recall", "close", "remove", "replace"] {
        let work = planner.returned_worker(&core, &mut owner, key).await;
        let op_id = Uuid::now_v7();
        work.queue(&mut planner.lead_client, op_id, "Original brief")
            .await;
        let state = match key {
            "recall" => {
                mutate(
                    &mut planner.lead_client,
                    "task.recall",
                    json!({
                        "queued_dispatch_id":op_id, "why":"The first request was withdrawn",
                    }),
                )
                .await;
                let mut args = stop(&work.worker);
                args["stop_now"] = json!(true);
                let stopped = mutate(&mut owner, "agent.stop", args).await;
                assert_eq!(stopped["terminal"]["state"], "exited");
                "withdrawn"
            }
            "close" => {
                mutate(
                    &mut owner,
                    "task.close",
                    json!({
                        "task_id":work.task, "outcome":"abandoned", "note":"No further work",
                    }),
                )
                .await;
                "withdrawn"
            }
            "remove" => {
                mutate(
                    &mut owner,
                    "role.remove",
                    json!({"role_id":work.worker["role"]["id"]}),
                )
                .await;
                "withdrawn"
            }
            _ => {
                let replacement = Uuid::now_v7();
                work.queue(&mut planner.lead_client, replacement, "Revised brief")
                    .await;
                let task = detail(&mut owner, &work.task).await;
                assert_eq!(queue_entry(&task, replacement)["state"], "queued");
                assert!(queue_entry(&task, op_id)["superseded_at"].is_string());
                "superseded"
            }
        };
        let task = settled(&mut owner, &work.task, op_id, state).await;
        assert_eq!(work_assignments(&task).len(), 1);
        assert_eq!(
            settlement_notice(&mut owner, &planner, op_id).await["result"],
            state
        );
        assert!(
            core.launches.try_recv().is_err(),
            "settled dispatch started a process"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_attempt_two_and_review_round_two_resume_after_their_return_stops() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (_, pm_launch) = core
        .launch(&mut owner, &project, &account, "pm", "pm")
        .await;
    let (lead, lead_launch) = core
        .launch(&mut owner, &project, &account, "lead", "lead")
        .await;
    let (worker, worker_launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let (reviewer, reviewer_launch) = core
        .launch(&mut owner, &project, &account, "reviewer", "reviewer")
        .await;
    let (mut pm, _) = core.capability(&pm_launch).await;
    let (mut lead_client, _) = core.capability(&lead_launch).await;
    let (mut worker_client, _) = core.capability(&worker_launch).await;
    let (mut reviewer_client, _) = core.capability(&reviewer_launch).await;
    let mut worker_hook = claude_peer(&core, &worker_launch, &worker).await;
    let mut reviewer_hook = claude_peer(&core, &reviewer_launch, &reviewer).await;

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

    let created = mutate(
        &mut pm,
        "task.create",
        json!({"project_id":project,"kind":"research","title":"Check the count"}),
    )
    .await;
    let task = &created["task"]["id"];
    mutate(
        &mut pm,
        "task.dispatch",
        dispatch(task, &lead, "lead", "Coordinate the report"),
    )
    .await;
    mutate(
        &mut lead_client,
        "task.dispatch",
        dispatch(task, &worker, "work", "Write the report"),
    )
    .await;
    let first = mutate(
        &mut worker_client,
        "task.return",
        json!({"task_id":task,"result":"ready","summary":"Ready","report":"First count"}),
    )
    .await;
    assert_eq!(
        mutate(&mut owner, "agent.stop", stop(&worker)).await["outcome"],
        "pending"
    );
    mutate(
        &mut lead_client,
        "task.dispatch",
        dispatch(task, &reviewer, "review", "Review the first count"),
    )
    .await;
    mutate(&mut reviewer_client, "review.submit", json!({
        "task_id":task,"of":{"kind":"report","report_id":first["task"]["report_id"]},
        "verdict":"changes","findings":[{"severity":"blocking","trigger":"observed","text":"Fix the count"}],
        "report":"First review"
    })).await;

    let work_args = dispatch(task, &worker, "work", "Fix F1.1 using the full count");
    let work_op = Uuid::now_v7();
    let queued = lead_client
        .mutation("task.dispatch", work_args.clone(), work_op)
        .await;
    let queued = ok(&queued).clone();
    assert!(queued.get("assignment_id").is_none());
    assert_eq!(queued["queued_dispatch"]["attempt"], 2);
    assert_eq!(queued["queued_dispatch"]["reason"], "author_running");
    assert_eq!(
        queued["task"]["holder"]["holder"]["role_id"],
        lead["role"]["id"]
    );
    let (next_lead, next_lead_launch) = core
        .launch(&mut owner, &project, &account, "next-lead", "lead")
        .await;
    mutate(
        &mut owner,
        "task.reassign",
        json!({
            "project_id":project, "task_ids":[task],
            "from":{"kind":"role","role_id":lead["role"]["id"]},
            "to":{"kind":"role","role_id":next_lead["role"]["id"]}
        }),
    )
    .await;

    end_turn(&mut worker_hook, &worker, &worker_launch).await;
    let ended = owner
        .req(
            "terminal.wait",
            json!({
                "watch":[{"terminal_id":worker["terminal"]["id"],"generation":worker["terminal"]["generation"]}],
                "until":["ended"], "wait_ms":5000,
            }),
        )
        .await;
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    let held = detail(&mut owner, task).await;
    let attempt = queue_entry(&held, work_op);
    assert_eq!(attempt["state"], "queued");
    assert_eq!(
        attempt["reason"], "stopped_by_person",
        "the work attempt must wait for the person's Resume: {attempt}"
    );
    assert!(attempt.get("assignment_id").is_none());
    assert_eq!(attempt["dispatcher"]["role_id"], next_lead["role"]["id"]);
    assert_eq!(held["holder"]["holder"]["role_id"], next_lead["role"]["id"]);
    let approvals = owner
        .req("control.approval.list", json!({"project_id":project}))
        .await;
    // The only dispatch that could have asked for approval so far is this work attempt.
    assert!(
        ok(&approvals)["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .all(|card| card["op"] != "task.dispatch"),
        "the held work must not have an approval card: {approvals}"
    );
    assert!(
        core.launches.try_recv().is_err(),
        "the worker launched before the person's Resume"
    );
    mutate(
        &mut owner,
        "agent.relaunch",
        json!({
            "role_id":worker["role"]["id"],
            "expect_generation":worker["terminal"]["generation"],
            "session":"resume",
            "account_id":account, "expect_account_id":account,
            "wait_ms":1,
        }),
    )
    .await;
    let resumed_worker = core.launches.recv_timeout(BOUND).unwrap();
    assert_resume(
        &worker_launch,
        &resumed_worker,
        "Fix F1.1 using the full count",
    );
    let replayed = lead_client
        .mutation("task.dispatch", work_args, work_op)
        .await;
    assert_eq!(ok(&replayed), &queued);
    let (mut lead_client, _) = core.capability(&next_lead_launch).await;
    let (mut worker_client, welcome) = core.capability(&resumed_worker).await;
    assert_eq!(welcome["principal"]["generation"], 2);
    let fixed = mutate(
        &mut worker_client,
        "task.return",
        json!({"task_id":task,"result":"ready","summary":"Fixed","report":"Second count"}),
    )
    .await;
    ok(&lead_client
        .req(
            "review.resolve",
            json!({
                "task_id":task,"finding":"F1.1","action":"fixed","ref":fixed["task"]["report_id"]
            }),
        )
        .await);

    let queued = mutate(
        &mut lead_client,
        "task.dispatch",
        dispatch(task, &reviewer, "review", "Verify the full count"),
    )
    .await;
    assert_eq!(queued["queued_dispatch"]["attempt"], 2);
    assert_eq!(queued["queued_dispatch"]["reason"], "author_running");
    end_turn(&mut reviewer_hook, &reviewer, &reviewer_launch).await;
    approve_dispatch(&mut owner, &project, task, &next_lead["role"]["id"]).await;
    let resumed_reviewer = core.launches.recv_timeout(BOUND).unwrap();
    assert_resume(&reviewer_launch, &resumed_reviewer, "This is round 2");
    let (_, welcome) = core.capability(&resumed_reviewer).await;
    assert_eq!(welcome["principal"]["generation"], 2);

    let detail = owner
        .req("task.get", json!({"task":{"task_id":task}}))
        .await;
    let detail = &ok(&detail)["task"];
    let queue = detail["queued_dispatches"].as_array().unwrap();
    assert_eq!(queue.len(), 2);
    for purpose in ["work", "review"] {
        let item = queue
            .iter()
            .find(|item| item["purpose"] == purpose)
            .unwrap();
        assert_eq!(item["state"], "admitted");
        assert_eq!(item["dispatcher"]["role_id"], next_lead["role"]["id"]);
        let assignments = detail["assignments"].as_array().unwrap();
        let assignment = assignments
            .iter()
            .find(|assignment| assignment["id"] == item["assignment_id"])
            .unwrap();
        assert_eq!(assignment["attempt"], 2);
        assert_eq!(assignment["generations"].as_array().unwrap().len(), 1);
        assert_eq!(assignment["generations"][0]["generation"], 2);
    }
    for launch in [
        &worker_launch,
        &resumed_worker,
        &reviewer_launch,
        &resumed_reviewer,
    ] {
        assert_eq!(
            launch
                .input_bytes
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
    }
}

/// Event: the owner paused the project while its workers were still in the turn that their next
/// attempt waits for. One account was named by the lead that started the worker, the other by the
/// person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_dispatch_starts_nobody_in_a_paused_project() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    // No approval of the account stands between the queue and the launch.
    let free = json!({"account_id":planner.account, "overage":"none"});
    ok(&owner.req("account.update", free).await);
    let (project, account) = (planner.project.clone(), planner.account.clone());
    let (_, launch) = core
        .launch(&mut owner, &project, &account, "starter", "lead")
        .await;
    let (mut starter, _) = core.capability(&launch).await;
    let named = planner.returned_worker(&core, &mut starter, "named").await;
    let chosen = planner.returned_worker(&core, &mut owner, "chosen").await;
    let mut queued = Vec::new();
    for work in [named, chosen] {
        let op_id = Uuid::now_v7();
        work.queue(&mut planner.lead_client, op_id, "Run the second attempt")
            .await;
        queued.push((work, op_id));
    }
    core.pause_project(&project);

    for (work, op_id) in &mut queued {
        work.end_turn().await;
        let task = settled(&mut owner, &work.task, *op_id, "refused").await;
        let error = &queue_entry(&task, *op_id)["error"];
        assert_eq!(error["details"]["reason"], "project_paused", "{error}");
        assert_eq!(work_assignments(&task).len(), 1);
        let notice = settlement_notice(&mut owner, &planner, *op_id).await;
        assert_eq!(&notice["error"], error);
    }
    let asked = owner
        .req("control.approval.list", json!({"project_id":project}))
        .await;
    assert_eq!(ok(&asked)["approvals"], json!([]));
    assert!(
        core.launches.try_recv().is_err(),
        "a paused project started"
    );
}

/// ADE-1246: a return waits for the person's yes, and the person starts the stopped worker
/// meanwhile. The queue then finds a later generation of the worker, busy in a turn. The return is
/// not refused, and it is not sent on as a letter, which would ask nobody: it stays queued with its
/// card open. After the yes and the end of that turn it starts the worker with the brief, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_that_waits_for_the_yes_is_not_sent_past_it_to_a_worker_the_person_started() {
    const BRIEF: &str = "Run the second attempt with the full count";
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let mut work = planner.returned_worker(&core, &mut owner, "worker").await;
    let id = Uuid::now_v7();
    work.queue(&mut planner.lead_client, id, BRIEF).await;
    work.end_turn().await;
    let lead = planner.lead["role"]["id"].clone();
    let card = pending_dispatch(&mut owner, &planner.project, &work.task, &lead).await;
    assert!(
        core.launches.try_recv().is_err(),
        "the worker started before the yes"
    );

    // The person starts the stopped worker, and it is in a turn when the queue looks.
    mutate(
        &mut owner,
        "agent.relaunch",
        json!({
            "role_id":work.worker["role"]["id"],
            "expect_generation":work.worker["terminal"]["generation"],
            "session":"resume",
            "account_id":planner.account, "expect_account_id":planner.account,
            "wait_ms":1,
        }),
    )
    .await;
    let started = core
        .launches
        .recv_timeout(BOUND)
        .expect("the person's start of the stopped worker");
    assert!(
        !started.args.iter().any(|arg| arg.contains(BRIEF)),
        "the person's start took the return before the yes: {:?}",
        started.args
    );
    let mut again = work.worker.clone();
    again["terminal"]["generation"] = json!(2);
    // The session goes on where it stood: its start says that it was resumed, and what it has
    // written so far is left as it is.
    let (mut peer, _) = core.hello(started.pid, None, FEATURES).await;
    let resumed = json!({"transcript_path":transcript(&started), "source":"resume"});
    hook(&mut peer, &again, &started.session, "SessionStart", resumed).await;
    reason(
        &peer.req("core.status", json!({})).await,
        "capability_required",
    );
    let typed = json!({"prompt":"Check the dates first"});
    hook(
        &mut peer,
        &again,
        &started.session,
        "UserPromptSubmit",
        typed,
    )
    .await;

    // Several looks of the queue, which comes by twice a second.
    let began = std::time::Instant::now();
    while began.elapsed() < Duration::from_millis(2000) {
        let task = detail(&mut owner, &work.task).await;
        let entry = queue_entry(&task, id);
        assert_eq!(
            entry["state"], "queued",
            "the return left the queue before the yes: {entry}"
        );
        assert!(entry.get("assignment_id").is_none(), "{entry}");
        assert_eq!(work_assignments(&task).len(), 1, "{task}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let cards = owner
        .req(
            "control.approval.list",
            json!({"project_id":planner.project}),
        )
        .await;
    let open = ok(&cards)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["id"] == card)
        .expect("the card of the return");
    assert_eq!(open["state"], "pending", "{cards}");
    let mail = owner
        .req(
            "mail.list",
            json!({
                "project_id":planner.project,
                "holder":{"kind":"role","role_id":work.worker["role"]["id"]},
            }),
        )
        .await;
    let sent_on = ok(&mail)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|letter| {
            letter["text"]
                .as_str()
                .is_some_and(|text| text.contains(BRIEF))
        })
        .count();
    assert_eq!(
        sent_on, 0,
        "the return went on as a letter before the yes: {mail}"
    );
    assert!(
        core.launches.try_recv().is_err(),
        "the return started the worker before the yes"
    );

    assert_eq!(
        decide_dispatch(&mut owner, &card, "approve").await["state"],
        "approved"
    );
    end_turn(&mut peer, &again, &started).await;
    let resumed = core
        .launches
        .recv_timeout(BOUND)
        .expect("the return never started the worker after the yes and the end of its turn");
    assert_resume(&started, &resumed, BRIEF);
    let task = settled(&mut owner, &work.task, id, "admitted").await;
    assert_eq!(work_assignments(&task).len(), 2, "{task}");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        core.launches.try_recv().is_err(),
        "the return started the worker twice"
    );
}

/// ADE-1143: a task sent back to a worker whose account stands at the start bound, below the
/// project's own threshold.
mod at_the_bound {
    use super::super::account_plan::{
        Pair, SAFE_CLAUDE_MANAGED_SETTINGS, approve_claude_copy, assert_home, pack_git,
    };
    use super::*;
    use std::time::Instant;

    const AGAIN: &str = "Count the rows again at the bound";
    const USED: u8 = 98;

    /// A stored reading of the account's five-hour window, in the shape the account fixture
    /// writes, under the store's own lock.
    fn reading(core: &Core, account: &str, percent: u8, reset: i64) {
        let store = core.service().store_handle().unwrap();
        let _held = store.lock().unwrap();
        let at = now();
        let reading = json!({
            "source": "claude_usage_control", "read_at": crate::supervisor::timestamp(at),
            "asked_at": at, "verdict": "room",
            "windows": [{"name":"five_hour", "used_percent":percent,
                         "resets_at":crate::supervisor::timestamp(reset),
                         "window_minutes":300, "reached":false}],
        });
        core.db()
            .execute(
                "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(account_id) DO UPDATE SET reading=excluded.reading,
                 read_at=excluded.read_at",
                rusqlite::params![account, reading.to_string(), at],
            )
            .unwrap();
    }

    /// The project's own threshold stays at 99 %, and the project waits for the reset there.
    async fn waits_for_the_reset(core: &Core, project: &str) {
        let features: Vec<_> = FEATURES
            .iter()
            .copied()
            .chain(["account_limit_policy"])
            .collect();
        let (mut owner, _) = core.hello(core.owner_pid, None, &features).await;
        let saved = owner
            .req("account.limit_policy.get", json!({"project_id": project}))
            .await;
        let set = owner
            .req(
                "account.limit_policy.set",
                json!({"project_id": project, "expected_revision": ok(&saved)["revision"],
                       "policy": {"used_percent": 99, "action": "wait_for_reset"}}),
            )
            .await;
        ok(&set);
    }

    struct Returned {
        core: Core,
        owner: Client,
        pair: Pair,
        planner: Planner,
        work: ReturnedWork,
        op: Uuid,
        reset: i64,
    }

    impl Returned {
        /// The worker has handed in, the lead has sent the task back while the worker's turn
        /// still runs, and the worker's account reads 98 % when that turn ends.
        async fn at_the_bound(moves: bool) -> Self {
            Self::prepared(moves, |_, _| ()).await.0
        }

        /// `before` sets its hooks ahead of the end of the worker's turn, which the queue waits
        /// for. It is given the returned task.
        async fn prepared<T>(moves: bool, before: impl FnOnce(&Core, &Value) -> T) -> (Self, T) {
            // A minute of the queue lasts 600 ms here.
            let core = Core::start_fixture(
                FakeContainment::Cgroup,
                "recovery_retry_ms = 100\n",
                Some(SAFE_CLAUDE_MANAGED_SETTINGS),
            );
            let mut owner = core.owner().await;
            let pair = Pair::claude(&core, &mut owner, false).await;
            approve_claude_copy(&core, &pair.project, &[&pair.second]);
            if !moves {
                waits_for_the_reset(&core, &pair.project).await;
            }
            let mut planner = Planner::with_account(
                &core,
                &mut owner,
                pair.project.clone(),
                pair.first.id.clone(),
            )
            .await;
            let mut work = planner.returned_worker(&core, &mut owner, "worker").await;
            let op = Uuid::now_v7();
            work.queue(&mut planner.lead_client, op, AGAIN).await;
            let reset = (now() / 1000 + 3600) * 1000;
            reading(&core, &pair.first.id, USED, reset);
            // Nothing proves that the vendor charges no extra here, so the default bound stands.
            let proved_off = core
                .service()
                .store_handle()
                .unwrap()
                .lock()
                .unwrap()
                .account(&pair.first.id)
                .unwrap()
                .unwrap()
                .vendor_off(now())
                .is_some();
            assert!(!proved_off, "the scene must not prove extra usage off");
            let hooks = before(&core, &work.task);
            work.end_turn().await;
            let scene = Self {
                core,
                owner,
                pair,
                planner,
                work,
                op,
                reset,
            };
            (scene, hooks)
        }

        /// Gives the person's yes where the core asks one for this dispatch.
        async fn approve_if_asked(&mut self) {
            let list = self
                .owner
                .req(
                    "control.approval.list",
                    json!({"project_id":self.planner.project}),
                )
                .await;
            let card = ok(&list)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["state"] == "pending" && item["op"] == "task.dispatch")
                .map(|card| card["id"].clone());
            if let Some(card) = card {
                decide_dispatch(&mut self.owner, &card, "approve").await;
            }
        }

        /// The start that the queue makes for the task, with the person's yes where one is asked.
        async fn starts(&mut self) -> Launch {
            let began = Instant::now();
            loop {
                if let Ok(launch) = self.core.launches.try_recv() {
                    return launch;
                }
                self.approve_if_asked().await;
                assert!(began.elapsed() < BOUND, "the returned task never started");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        fn dispatch_notices(messages: &Value, op: Uuid) -> usize {
            messages
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|message| message.get("notice"))
                .filter(|notice| {
                    notice["event"] == "dispatch_settled"
                        && notice["queued_dispatch_id"] == op.to_string()
                })
                .count()
        }
    }

    /// Where the project moves and another subscription has room, the return takes the move the
    /// threshold takes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_return_at_the_bound_moves_where_the_project_moves() {
        let mut scene = Returned::at_the_bound(true).await;
        let resumed = scene.starts().await;
        assert_home(&resumed, &scene.pair.second);
        assert_resume(&scene.work.launch, &resumed, AGAIN);
        let task = settled(&mut scene.owner, &scene.work.task, scene.op, "admitted").await;
        assert_eq!(work_assignments(&task).len(), 2);
        assert!(
            scene.core.launches.try_recv().is_err(),
            "the return started twice"
        );
    }

    /// ADE-1143: the return found room on the other account of the plan, and a person begins a
    /// handover of the stopped worker while the queue asks who pays there. The handover waits
    /// for that person, and the return starts nobody over it: it keeps its place in the queue.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_return_starts_nobody_over_a_handover_saved_while_the_payer_is_asked() {
        let (mut scene, asked) = Returned::prepared(true, |core, task| {
            pack_git(core, true);
            let service = core.service();
            service
                .pty
                .park_after_dispatch_payer(task.as_str().unwrap())
        })
        .await;
        assert!(
            asked.parks_within(BOUND),
            "the return never asked who pays on the other account"
        );
        let worker = &scene.work.worker;
        let handover = json!({
            "role_id": worker["role"]["id"],
            "expect_generation": worker["terminal"]["generation"],
            "session": "new",
            "account_id": scene.pair.second.id,
            "expect_account_id": scene.pair.second.id,
            "wait_ms": 1,
            "handover": {"note": "skip", "confirm": true},
        });
        let preview = mutate(&mut scene.owner, "agent.relaunch", handover).await;
        assert_eq!(
            preview["handover"]["phase"], "confirming",
            "the scene's handover that waits for the person: {preview}"
        );
        asked.open();
        // The queue is looked through twice a second.
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(3000) {
            if let Ok(launch) = scene.core.launches.try_recv() {
                panic!(
                    "the return started its worker over a handover that waits for the person: {:?}",
                    launch.args
                );
            }
            let task = detail(&mut scene.owner, &scene.work.task).await;
            let entry = queue_entry(&task, scene.op);
            assert_eq!(
                entry["state"], "queued",
                "the return lost its place in the queue: {entry}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The person cancels the handover, and the return goes out once.
        let cancel = json!({
            "role_id": scene.work.worker["role"]["id"],
            "action": "cancel",
            "handover_id": preview["handover"]["id"],
        });
        mutate(&mut scene.owner, "agent.handover_confirm", cancel).await;
        let resumed = scene.starts().await;
        assert_home(&resumed, &scene.pair.second);
        assert_resume(&scene.work.launch, &resumed, AGAIN);
        let task = settled(&mut scene.owner, &scene.work.task, scene.op, "admitted").await;
        assert_eq!(work_assignments(&task).len(), 2);
        assert!(
            scene.core.launches.try_recv().is_err(),
            "the return started twice"
        );
    }

    /// A project that waits, waits: the return stays in the queue with the limit and its time,
    /// and goes out on the same account once a newer reading shows room.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_return_at_the_bound_waits_where_the_project_waits() {
        let mut scene = Returned::at_the_bound(false).await;
        let began = Instant::now();
        let entry = loop {
            if let Ok(launch) = scene.core.launches.try_recv() {
                panic!(
                    "the return began a turn where the project waits: {:?}",
                    launch.args
                );
            }
            scene.approve_if_asked().await;
            let task = detail(&mut scene.owner, &scene.work.task).await;
            let entry = queue_entry(&task, scene.op).clone();
            assert_eq!(
                entry["state"], "queued",
                "the return must wait for room in the queue: {entry}"
            );
            if entry["error"].is_object() {
                break entry;
            }
            assert!(
                began.elapsed() < BOUND,
                "the queue never said what the return waits for: {entry}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert!(entry.get("assignment_id").is_none(), "{entry}");
        assert_eq!(entry["error"]["code"], "account_unusable", "{entry}");
        let details = &entry["error"]["details"];
        assert_eq!(details["account_id"], scene.pair.first.id, "{entry}");
        assert_eq!(details["limit_percent"], USED, "{entry}");
        assert_eq!(details["percent"], USED, "{entry}");
        assert_eq!(details["window"], "five_hour", "{entry}");
        assert_eq!(
            details["resets_at"],
            crate::supervisor::timestamp(scene.reset),
            "{entry}"
        );
        for offer in ["confirm_full_limit", "confirm_unknown_limit"] {
            assert!(details[offer].is_null(), "nobody is asked here: {entry}");
        }
        // The queue shows the reason, so the worker's tab is not stopped at the gate: it stopped
        // for its hand-in.
        let gate_stop: Option<String> = scene
            .core
            .db()
            .query_row(
                "SELECT json_extract(launch, '$.adapter.binding.gate_stop') FROM generations
                 WHERE terminal_id = ?1 AND n = 1",
                [scene.work.worker["terminal"]["id"].as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            gate_stop, None,
            "the return's worker has a stop at the gate"
        );

        // A newer reading of the same account shows room.
        reading(&scene.core, &scene.pair.first.id, 20, scene.reset);
        let resumed = scene.starts().await;
        assert_home(&resumed, &scene.pair.first);
        assert_resume(&scene.work.launch, &resumed, AGAIN);
        let task = settled(&mut scene.owner, &scene.work.task, scene.op, "admitted").await;
        assert_eq!(work_assignments(&task).len(), 2);
        // The queue is looked through twice a second.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(
            scene.core.launches.try_recv().is_err(),
            "the return started twice"
        );
        let mail = scene
            .owner
            .req(
                "mail.list",
                json!({
                    "project_id":scene.planner.project,
                    "holder":{"kind":"role","role_id":scene.planner.lead["role"]["id"]},
                }),
            )
            .await;
        assert_eq!(
            Returned::dispatch_notices(&ok(&mail)["messages"], scene.op),
            1,
            "the lead hears of the one admission: {mail}"
        );
    }
}
