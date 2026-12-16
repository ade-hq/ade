use super::*;

async fn mutate(client: &mut Client, op: &str, args: Value) -> Value {
    ok(&client.mutation(op, args, Uuid::now_v7()).await).clone()
}

fn dispatch(task_id: &Value, target: &Value, purpose: &str, note: &str) -> Value {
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

async fn claude_peer(core: &Core, launch: &Launch, role: &Value) -> Client {
    let home = PathBuf::from(launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
    let projects = home.join("projects").join("team-fixture");
    fs::create_dir_all(&projects).unwrap();
    let transcript = projects.join(format!("{}.jsonl", launch.session));
    fs::write(&transcript, b"").unwrap();
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    peer.send(&report(role, &launch.session, &transcript)).await;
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

async fn approve_dispatch(owner: &mut Client, project: &str, task: &Value, dispatcher: &Value) {
    let approval = tokio::time::timeout(BOUND, async {
        loop {
            let list = owner
                .req("control.approval.list", json!({"project_id":project}))
                .await;
            let detail = owner
                .req("task.get", json!({"task":{"task_id":task}}))
                .await;
            let task = &ok(&detail)["task"];
            let waiting = task["queued_dispatches"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["state"] == "queued" && item["reason"] == "approval_pending");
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
    .unwrap();
    let decided = owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval,"decision":"approve"}),
        )
        .await;
    assert_eq!(ok(&decided)["approval"]["state"], "approved");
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
    mutate(
        &mut owner,
        "task.policy.set",
        json!({"project_id":project,"policy":policy}),
    )
    .await;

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
    approve_dispatch(&mut owner, &project, task, &next_lead["role"]["id"]).await;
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
