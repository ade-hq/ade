//! Dispatch through the real core with fake vendor processes.
use std::io::Write as _;

use super::*;

mod in_settings;

const BRIEF: &str = "Check the example and write the findings";

struct Team {
    owner: Client,
    project: String,
    claude: String,
    lead: Value,
    lead_launch: Launch,
}

impl Team {
    async fn start(core: &Core) -> Self {
        let mut owner = core.owner().await;
        let project = core.project("team");
        let claude = Account::register(
            core,
            &mut owner,
            "claude-subscription",
            AccountClient::ClaudeCode,
            false,
        )
        .await
        .id;
        core.launch(&mut owner, &project, &claude, "pm", "pm").await;
        let (lead, lead_launch) = core
            .launch(&mut owner, &project, &claude, "planner", "lead")
            .await;
        Self {
            owner,
            project,
            claude,
            lead,
            lead_launch,
        }
    }

    async fn assignment(&mut self, target: &Value, title: &str) -> Value {
        let created = self
            .owner
            .mutation(
                "task.create",
                json!({"project_id":self.project,"title":title,"kind":"routine"}),
                Uuid::now_v7(),
            )
            .await;
        let task = &ok(&created)["task"]["id"];
        let delegated = self
            .owner
            .mutation(
                "task.dispatch",
                json!({"task_id":task,"to":{"kind":"role","role_id":self.lead["role"]["id"]},"purpose":"lead"}),
                Uuid::now_v7(),
            )
            .await;
        ok(&delegated);
        json!({"task_id":task,"to":{"kind":"role","role_id":target["role"]["id"]},
            "purpose":"work","note":BRIEF})
    }

    async fn codex(
        &mut self,
        core: &Core,
        launches: &mpsc::Receiver<Launch>,
    ) -> (Account, Value, Launch) {
        let account = Account::create_codex(&mut self.owner, "codex-one").await;
        account.catalogue(&["gpt-6.2-sol"]);
        let started = start_codex(&mut self.owner, &self.project, &account, "worker").await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(core, &started["terminal"], &launch, false).await;
        wait("the Codex rollout is resumable", || {
            (adapter(core, &started["terminal"])?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        (account, started, launch)
    }

    async fn resume(&mut self, role: &Value, launches: &mpsc::Receiver<Launch>) -> (Value, Launch) {
        let mut args = stop(role);
        args["session"] = json!("resume");
        let resumed = self
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        (ok(&resumed).clone(), launches.recv_timeout(BOUND).unwrap())
    }
}

async fn dispatch(client: &mut Client, args: Value) -> Value {
    client.mutation("task.dispatch", args, Uuid::now_v7()).await
}

fn launched(launches: &mpsc::Receiver<Launch>, session: &str, message: &str) -> Launch {
    let launch = launches.recv_timeout(BOUND).expect(message);
    assert_eq!(launch.session, session);
    assert!(
        launch.args.last().unwrap().contains(BRIEF),
        "{:?}",
        launch.args
    );
    launch
}

async fn codex_turn(core: &Core, account: &Account, role: &Value, launch: &Launch, event: &str) {
    let path = account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    let time = timestamp(now());
    let row = json!({"type":"event_msg","timestamp":time,
        "payload":{"type":event,"turn_id":"fixture-turn"}});
    writeln!(file, "{row}").unwrap();
    let state = if event == "task_started" {
        "running"
    } else {
        "waiting_input"
    };
    wait(state, || {
        (adapter(core, &role["terminal"])?["binding"]["state"] == state).then_some(())
    })
    .await;
}

fn assert_no_letter(core: &Core, role: &Value) {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let role = role["role"]["id"].as_str().unwrap();
    assert!(store.role_queued_mail(role).unwrap().is_empty());
}

fn assert_one_letter(core: &Core, role: &Value) {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let role = role["role"]["id"].as_str().unwrap();
    assert_eq!(store.role_queued_mail(role).unwrap().len(), 1);
}

fn assert_unread_without_resume(response: &Value) {
    let result = ok(response);
    assert!(
        result["assignment_id"].is_string() && result["unread_dispatch"]["resume"] == false,
        "dispatch must assign the task and keep a possible draft safe: {response}"
    );
}

async fn task_detail(client: &mut Client, task: &Value) -> Value {
    let response = client
        .req("task.get", json!({"task":{"task_id":task}}))
        .await;
    ok(&response)["task"].clone()
}

async fn terminal_call(window: &mut Client, op: &str, args: Value) -> Value {
    window.id += 1;
    window
        .send(&json!({"t":"req","id":window.id,"op":op,"args":args}))
        .await;
    tokio::time::timeout(BOUND, async {
        loop {
            let len = window.stream.read_u32().await.unwrap();
            let kind = window.stream.read_u8().await.unwrap();
            let mut body = vec![0; usize::try_from(len - 1).unwrap()];
            window.stream.read_exact(&mut body).await.unwrap();
            if kind == 0 {
                let frame: Value = serde_json::from_slice(&body).unwrap();
                if frame["id"] == window.id {
                    return ok(&frame).clone();
                }
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_resumed_without_a_brief_starts_the_task_in_the_same_thread() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, launch) = team.codex(&core, &launches).await;
    let (idle, resumed) = team.resume(&first, &launches).await;
    assert_eq!(resumed.session, launch.session);
    let args = team.assignment(&idle, "Pristine resume").await;
    let response = dispatch(&mut team.owner, args).await;
    let next = launched(
        &launches,
        &resumed.session,
        "dispatch did not start idle Codex",
    );
    assert_ne!(next.pid, resumed.pid);
    assert!(
        response["result"]["queued_dispatch"].is_object(),
        "{response}"
    );
    assert_no_letter(&core, &idle);
    let latest = json!({"terminal":{"id":idle["terminal"]["id"],"generation":3}});
    prove_codex(&core, &latest["terminal"], &next, true).await;
    codex_turn(&core, &account, &latest, &next, "task_started").await;
}

async fn billing_approval_keeps_the_source_running(kind: &str, reason: &str) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (idle, resumed) = team.resume(&first, &launches).await;
    let updated = team
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":kind,"overage":"unknown"}),
        )
        .await;
    ok(&updated);
    let args = team.assignment(&idle, "Billing blocks idle dispatch").await;
    let task = args["task_id"].clone();
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let response = dispatch(&mut lead, args).await;
    let op = ok(&response)["queued_dispatch"]["op_id"]
        .as_str()
        .unwrap_or_else(|| panic!("billing must be checked through the queue: {response}"));
    let summary = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut team.owner, &task).await;
            let queue = &detail["queued_dispatches"][0];
            assert_eq!(queue["op_id"], op);
            if queue["state"] != "queued" || queue["reason"] == "approval_pending" {
                return detail;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the dispatcher did not receive a billing approval request");
    let entry = &summary["queued_dispatches"][0];
    assert_eq!(entry["state"], "queued", "{entry}");
    assert_eq!(entry["reason"], "approval_pending", "{entry}");
    let (mut worker, _) = core.capability(&resumed).await;
    let visible = task_detail(&mut worker, &task).await;
    assert_eq!(visible["queued_dispatches"][0]["op_id"], op);
    let early = worker
        .mutation(
            "task.return",
            json!({"task_id":task,"result":"blocked","summary":"Waiting for admission"}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(early["error"]["code"], "conflict", "{early}");
    assert_eq!(early["error"]["retryable"], true, "{early}");
    assert_eq!(early["error"]["details"]["task_key"], summary["key"]);
    assert_eq!(early["error"]["details"]["reason"], "approval_pending");
    let approvals = team
        .owner
        .req("control.approval.list", json!({"project_id":team.project}))
        .await;
    let approval = ok(&approvals)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch")
        .unwrap_or_else(|| panic!("no pending dispatch approval: {approvals}"));
    assert_eq!(approval["subject"]["terms"]["account_id"], account.id);
    assert!(
        approval["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!(reason))
    );
    assert_eq!(
        summary["holder"]["holder"]["role_id"],
        team.lead["role"]["id"]
    );
    assert!(terminal_generation(&core, &idle["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
    assert_no_letter(&core, &idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_dispatch_asks_for_a_stored_key_before_stopping() {
    billing_approval_keeps_the_source_running("api_key", "api_account").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_dispatch_asks_for_unknown_overage_before_stopping() {
    billing_approval_keeps_the_source_running("subscription", "overage_account").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_queued_task_launches_after_a_refusal_without_a_reason() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&first, &launches).await;
    let other = Account::create_codex(&mut team.owner, "codex-two").await;
    other.catalogue(&["gpt-6.2-sol"]);
    let second = start_codex(&mut team.owner, &team.project, &other, "second").await;
    let second_start = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&other, &second_start);
    prove_codex(&core, &second["terminal"], &second_start, false).await;
    wait("the second Codex rollout is resumable", || {
        (adapter(&core, &second["terminal"])?["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    let (second_idle, second_resume) = team.resume(&second, &launches).await;

    let updated = team
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":"api_key","overage":"unknown"}),
        )
        .await;
    ok(&updated);
    let first_task = team
        .assignment(&idle, "A dispatch that needs approval")
        .await;
    let task = first_task["task_id"].clone();
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let first_dispatch = dispatch(&mut lead, first_task).await;
    assert!(ok(&first_dispatch)["queued_dispatch"].is_object());
    // ApprovalRequired carries the approval ID and reasons, but no singular reason.
    let approval_id = tokio::time::timeout(BOUND, async {
        loop {
            let response = team
                .owner
                .req("control.approval.list", json!({"project_id":team.project}))
                .await;
            if let Some(approval) = ok(&response)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch")
            {
                return approval["id"].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the first dispatch did not ask for approval");
    let denied = team
        .owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval_id,"decision":"deny"}),
        )
        .await;
    assert_eq!(ok(&denied)["approval"]["state"], "denied");

    let next_task = team
        .assignment(&second_idle, "A task for the other worker")
        .await;
    let next_dispatch = dispatch(&mut team.owner, next_task).await;
    assert!(ok(&next_dispatch)["queued_dispatch"].is_object());
    launched(
        &launches,
        &second_resume.session,
        "the next queued task did not launch after the refusal",
    );
    let detail = task_detail(&mut team.owner, &task).await;
    assert_eq!(detail["queued_dispatches"][0]["state"], "refused");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_dispatch_spawn_failure_returns_the_task_and_tells_its_dispatcher() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (_, first, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&first, &launches).await;
    let args = team.assignment(&idle, "Spawn fails after the stop").await;
    let task = args["task_id"].clone();
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    core.machine
        .set_faults(|faults| faults.spawn_delay = Some(Duration::from_secs(6)));
    let response = dispatch(&mut lead, args).await;
    assert!(
        ok(&response)["queued_dispatch"].is_object(),
        "dispatch never reached the idle launch: {response}"
    );
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let terminal = idle["terminal"]["id"].as_str().unwrap();
    wait("the next generation failed to start", || {
        let store = shared.lock().unwrap();
        let failed = store.generation(terminal, 3).unwrap()?;
        failed.ended_at?;
        let stopped = store.generation(terminal, 2).unwrap().unwrap();
        assert_eq!(stopped.state, crate::store::GenerationState::Ended);
        assert_eq!(stopped.end_reason, Some(crate::store::EndReason::Closed));
        assert_eq!(
            failed.end_reason,
            Some(crate::store::EndReason::SpawnFailed)
        );
        assert_eq!(
            store.terminal(terminal).unwrap().unwrap().state,
            crate::wire::terminals::State::Exited
        );
        Some(())
    })
    .await;
    let detail = task_detail(&mut lead, &task).await;
    assert_eq!(
        detail["holder"]["holder"]["role_id"],
        team.lead["role"]["id"]
    );
    let queue = &detail["queued_dispatches"][0];
    assert_eq!(queue["state"], "admitted", "{queue}");
    let assignment = detail["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|assignment| assignment["id"] == queue["assignment_id"])
        .unwrap();
    assert_eq!(assignment["end"]["reason"], "start_failed", "{assignment}");
    let mail = lead
        .req(
            "mail.list",
            json!({
                "project_id":team.project,
                "task_id":task,
                "holder":{"kind":"role","role_id":team.lead["role"]["id"]},
            }),
        )
        .await;
    let notice = ok(&mail)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["to"]["role_id"] == team.lead["role"]["id"])
        .filter_map(|message| message.get("notice"))
        .find(|notice| {
            notice["event"] == "withdrawn" && notice["assignment_id"] == assignment["id"]
        })
        .unwrap_or_else(|| panic!("the dispatcher has no notice of the failed start: {mail}"));
    assert_eq!(notice["result"], "start_failed", "{notice}");
    assert_no_letter(&core, &idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_claude_without_an_open_wait_starts_with_the_task() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (worker, launch) = core
        .launch(
            &mut team.owner,
            &team.project,
            &team.claude,
            "worker",
            "worker",
        )
        .await;
    let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap();
    let transcript = PathBuf::from(home)
        .join("projects/fixture")
        .join(format!("{}.jsonl", launch.session));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, "").unwrap();
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    peer.send(&report(&worker, &launch.session, &transcript))
        .await;
    for (event, extra) in [
        ("UserPromptSubmit", json!({"prompt":"Read the brief"})),
        ("Stop", json!({})),
        ("Notification", json!({"notification_type":"idle_prompt"})),
    ] {
        let mut payload = extra;
        payload["session_id"] = json!(launch.session);
        payload["hook_event_name"] = json!(event);
        peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":worker["terminal"]["id"],"generation":worker["terminal"]["generation"],
            "source":"claude_hook","event":event,"payload":payload,"truncated":false,
            "payload_bytes":payload.to_string().len()
        }}))
        .await;
    }
    wait("Claude confirmed at rest", || {
        adapter(&core, &worker["terminal"])?["binding"]["idle_confirmed_at"]
            .is_string()
            .then_some(())
    })
    .await;
    let args = team.assignment(&worker, "Claude without a wait").await;
    let response = dispatch(&mut team.owner, args).await;
    launched(
        &core.launches,
        &launch.session,
        "dispatch did not start idle Claude Code",
    );
    assert!(
        response["result"]["queued_dispatch"].is_object(),
        "{response}"
    );
    assert_no_letter(&core, &worker);
}

async fn claude_before_first_turn(core: &Core, team: &mut Team) -> (Value, Launch) {
    let (worker, launch) = core
        .launch(
            &mut team.owner,
            &team.project,
            &team.claude,
            "worker",
            "worker",
        )
        .await;
    let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap();
    let transcript = PathBuf::from(home)
        .join("projects/fixture")
        .join(format!("{}.jsonl", launch.session));
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, "").unwrap();
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    peer.send(&report(&worker, &launch.session, &transcript))
        .await;
    wait("the Claude startup session can be resumed", || {
        let view = adapter(core, &worker["terminal"])?;
        let binding = &view["binding"];
        (binding["state"] == "waiting_input"
            && binding["session"]["resumable"] == true
            && binding["idle_confirmed_at"].is_null())
        .then_some(())
    })
    .await;
    (worker, launch)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_delivers_once_before_fresh_claude_confirms_idle() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (worker, launch) = claude_before_first_turn(&core, &mut team).await;
    let args = team
        .assignment(&worker, "Claude is ready for its first turn")
        .await;
    let task = args["task_id"].clone();
    let response = dispatch(&mut team.owner, args).await;
    let result = ok(&response);
    assert!(
        result["assignment_id"].is_string() && result["unread_dispatch"].is_object(),
        "fresh Claude before its idle prompt must get one mail assignment with a warning: {response}"
    );
    let (mut receiver, _) = core.capability(&launch).await;
    let inbox = receiver.req("mail.inbox", json!({"task_id":task})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{inbox}");
    assert!(messages[0]["text"].as_str().unwrap().contains(BRIEF));
    let ack = receiver
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await;
    ok(&ack);
    let inbox = receiver.req("mail.inbox", json!({"task_id":task})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]), "{inbox}");
    assert!(core.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_starts_verified_claude_after_a_resume_without_a_prompt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (worker, first) = core
        .launch(
            &mut team.owner,
            &team.project,
            &team.claude,
            "worker",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &worker["terminal"], &first, false).await;
    idle(&core, &mut peer, &worker["terminal"], &first).await;
    let (worker, resumed) = team.resume(&worker, &core.launches).await;
    assert_eq!(resumed.session, first.session);
    let _peer = verified_claude(&core, &worker["terminal"], &resumed, true).await;
    let args = team
        .assignment(&worker, "Resumed Claude is ready for its first turn")
        .await;
    let response = dispatch(&mut team.owner, args).await;
    assert!(ok(&response)["queued_dispatch"].is_object(), "{response}");
    launched(
        &core.launches,
        &first.session,
        "dispatch did not start the first turn in the verified Claude resume",
    );
    assert_no_letter(&core, &worker);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_warns_about_verified_claude_with_a_draft_before_its_first_turn() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (worker, _) = claude_before_first_turn(&core, &mut team).await;
    let attached = terminal_call(
        &mut team.owner,
        "terminal.attach",
        json!({"terminal_id":worker["terminal"]["id"],"mode":"control"}),
    )
    .await;
    terminal_call(
        &mut team.owner,
        "terminal.input",
        json!({"stream":attached["stream"],"expect_generation":worker["terminal"]["generation"],
            "data":"VW5zZW50IHRleHQ="}),
    )
    .await;
    terminal_call(
        &mut team.owner,
        "terminal.detach",
        json!({"stream":attached["stream"]}),
    )
    .await;
    let args = team.assignment(&worker, "Claude already has a draft").await;
    let response = dispatch(&mut team.owner, args).await;
    assert_unread_without_resume(&response);
    assert_one_letter(&core, &worker);
    assert!(terminal_generation(&core, &worker["terminal"], 1).is_some());
    assert!(core.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_checks_the_verified_claude_transcript_before_the_usage_pass() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (worker, launch) = claude_before_first_turn(&core, &mut team).await;
    let (mut peer, _) = core.hello(launch.pid, None, FEATURES).await;
    for (event, extra) in [
        ("UserPromptSubmit", json!({"prompt":"Read the brief"})),
        ("Stop", json!({})),
        ("Notification", json!({"notification_type":"idle_prompt"})),
    ] {
        let mut payload = extra;
        payload["session_id"] = json!(launch.session);
        payload["hook_event_name"] = json!(event);
        peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":worker["terminal"]["id"],"generation":worker["terminal"]["generation"],
            "source":"claude_hook","event":event,"payload":payload,"truncated":false,
            "payload_bytes":payload.to_string().len()
        }}))
        .await;
    }
    wait("Claude confirmed idle after its first turn", || {
        adapter(&core, &worker["terminal"])?["binding"]["idle_confirmed_at"]
            .is_string()
            .then_some(())
    })
    .await;
    let args = team
        .assignment(&worker, "Confirmed idle before the usage pass")
        .await;
    {
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let role = store
            .role(worker["role"]["id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        let row = store
            .terminal(worker["terminal"]["id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        let mut adapter = store
            .claude_generation(&row.id, row.generation)
            .unwrap()
            .unwrap();
        // Reproduce the interval between Claude's report and the next transcript inventory.
        // Under this lock no background inventory can update the cached flag mid-assertion.
        adapter.binding.session.resumable = false;
        store.save_claude(&row.id, &adapter).unwrap();
        let owner = ipc::owner_principal(crate::wire::common::AuthScheme::Peer);
        let idle = service.pty.dispatch_idle(
            &service,
            &store,
            &owner,
            &row,
            &role,
            args["task_id"].as_str().unwrap(),
        );
        assert!(
            matches!(idle, Ok(crate::pty::DispatchReadiness::Resume(_))),
            "the verified idle session's transcript must be enough to plan the dispatch"
        );
    }
    let response = dispatch(&mut team.owner, args).await;
    assert!(
        response["result"]["queued_dispatch"].is_object(),
        "{response}"
    );
    launched(
        &core.launches,
        &launch.session,
        "the verified thread did not resume",
    );
    assert_no_letter(&core, &worker);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_possible_draft_keeps_the_assignment_unread_without_restarting() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (_account, first, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&first, &launches).await;
    let attached = terminal_call(
        &mut team.owner,
        "terminal.attach",
        json!({"terminal_id":idle["terminal"]["id"],"mode":"control"}),
    )
    .await;
    terminal_call(
        &mut team.owner,
        "terminal.input",
        json!({"stream":attached["stream"],"expect_generation":idle["terminal"]["generation"],
            "data":"VW5zZW50IHRleHQ="}),
    )
    .await;
    terminal_call(
        &mut team.owner,
        "terminal.detach",
        json!({"stream":attached["stream"]}),
    )
    .await;
    let args = team.assignment(&idle, "With a draft").await;
    let response = dispatch(&mut team.owner, args).await;
    assert_unread_without_resume(&response);
    assert_one_letter(&core, &idle);
    assert!(terminal_generation(&core, &idle["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_after_a_turn_warns_and_resume_starts_the_existing_assignment() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, launch) = team.codex(&core, &launches).await;
    codex_turn(&core, &account, &worker, &launch, "task_started").await;
    codex_turn(&core, &account, &worker, &launch, "task_complete").await;
    let args = team.assignment(&worker, "After a Codex turn").await;
    let task_id = args["task_id"].clone();
    let response = dispatch(&mut team.owner, args).await;
    let assigned = ok(&response);
    assert_eq!(
        assigned["unread_dispatch"]["resume"], true,
        "dispatch must warn and offer to resume the existing assignment: {response}"
    );
    let assignment = assigned["assignment_id"].as_str().unwrap();
    assert_one_letter(&core, &worker);
    let (latest, resumed) = team.resume(&worker, &launches).await;
    assert_eq!(resumed.session, launch.session);
    assert!(
        resumed
            .args
            .last()
            .unwrap()
            .contains(&crate::agents::open_wait::read_mail(1)),
        "resume did not ask Codex to read the assignment: {:?}",
        resumed.args
    );
    prove_codex(&core, &latest["terminal"], &resumed, true).await;
    codex_turn(&core, &account, &latest, &resumed, "task_started").await;
    let detail = task_detail(&mut team.owner, &task_id).await;
    let work: Vec<_> = detail["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["purpose"] == "work")
        .collect();
    assert_eq!(work.len(), 1, "{detail}");
    assert_eq!(work[0]["id"], assignment);
    assert!(terminal_generation(&core, &worker["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_dispatches_to_a_pristine_resume_launch_only_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (_account, first, _) = team.codex(&core, &launches).await;
    let (resumed, idle) = team.resume(&first, &launches).await;
    let a = team.assignment(&resumed, "Parallel first").await;
    let b = team.assignment(&resumed, "Parallel second").await;
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let (a, b) = tokio::join!(dispatch(&mut lead, a), dispatch(&mut team.owner, b));
    let queued = [a, b]
        .into_iter()
        .filter(|response| response["result"]["queued_dispatch"].is_object())
        .count();
    assert_eq!(
        queued, 1,
        "one concurrent dispatch must reserve the idle generation"
    );
    launched(
        &launches,
        &idle.session,
        "neither concurrent dispatch launched Codex",
    );
    assert!(launches.recv_timeout(Duration::from_secs(1)).is_err());
}

#[derive(Clone, Copy)]
enum AgyDispatch {
    CreditsOn,
    SourceChanged,
    SilentLead,
    SilentPerson,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_antigravity_dispatch_checks_credits_again() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    antigravity_queued_dispatch(&core, AgyDispatch::CreditsOn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_antigravity_dispatch_reports_a_changed_source_before_credits() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    antigravity_queued_dispatch(&core, AgyDispatch::SourceChanged).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_antigravity_dispatch_asks_the_person_and_tells_its_dispatcher() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    antigravity_queued_dispatch(&core, AgyDispatch::SilentLead).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_antigravity_dispatch_by_the_person_ends_after_ten_checks() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    antigravity_queued_dispatch(&core, AgyDispatch::SilentPerson).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_queued_antigravity_dispatch_on_a_key_settles_as_paid_key() {
    use super::{
        failed_answers::agy,
        unseen_payer::{has_a_session, the_person_starts},
    };

    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_retry_ms = 60000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::start(&core).await;
    let (account, _, launches) = agy(&core, &mut team.owner).await;
    let first =
        the_person_starts(&mut team.owner, &team.project, &launches, (&account, true)).await;
    has_a_session(&core, &account, &first["terminal"]).await;
    let mut args = stop(&first);
    args["session"] = json!("resume");
    let resumed = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    let idle = ok(&resumed);
    launches.recv_timeout(BOUND).unwrap();
    let updated = team
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":"api_key","overage":"unknown"}),
        )
        .await;
    assert_eq!(ok(&updated)["account"]["kind"], "api_key");

    let args = team
        .assignment(idle, "A task on the key-backed account")
        .await;
    let task = args["task_id"].clone();
    let reply = dispatch(&mut team.owner, args).await;
    let op = ok(&reply)["queued_dispatch"]["op_id"]
        .as_str()
        .expect("the person's dispatch was not queued");
    let detail = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut team.owner, &task).await;
            let queue = &detail["queued_dispatches"][0];
            assert_eq!(queue["op_id"], op);
            if queue["state"] != "queued" {
                break detail;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the queued key-backed dispatch did not settle before its first retry");
    let queue = &detail["queued_dispatches"][0];
    assert_eq!(queue["state"], "refused", "{queue}");
    assert_eq!(queue["error"]["details"]["reason"], "paid_key", "{queue}");
    assert!(
        launches.try_recv().is_err(),
        "the key-backed account launched"
    );
}

/// The saved account selects the preflight. The plan still considers the same account if the
/// person clears that saved choice before the route is read again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preflighted_antigravity_new_session_reads_limits_only_once() {
    use super::{all_accounts::works_on_all, failed_answers::agy, unseen_payer::the_person_starts};

    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "reading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::start(&core).await;
    let (account, _, launches) = agy(&core, &mut team.owner).await;
    let first =
        the_person_starts(&mut team.owner, &team.project, &launches, (&account, true)).await;
    // Keep the account choice, with no live session for the periodic gate reader.
    let stopped = team
        .owner
        .mutation("agent.stop", stop(&first), Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    let pid = u32::try_from(first["terminal"]["process"]["pid"].as_u64().unwrap()).unwrap();
    wait("the initial Antigravity process to exit", || {
        core.machine.identity_of(pid).is_none().then_some(())
    })
    .await;
    works_on_all(&core, &team.project);
    let updated = team
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"unknown","limit_ceiling_percent":80}),
        )
        .await;
    assert_eq!(ok(&updated)["account"]["limit_ceiling_percent"], 80);
    let role = first["role"]["id"].as_str().unwrap();
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    // The relaunch has a lead's ordinary scope over a worker they started.
    let started_by = json!({"kind":"role","role_id":team.lead["role"]["id"]});
    assert_eq!(
        core.db()
            .execute(
                "UPDATE roles SET started_by = ?2 WHERE id = ?1",
                params![role, started_by.to_string()],
            )
            .unwrap(),
        1
    );

    let reads = Arc::new(AtomicUsize::new(0));
    let (asked, question) = mpsc::channel();
    let (release, kept) = mpsc::channel();
    let kept = Mutex::new(Some(kept));
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new({
            let reads = reads.clone();
            move |ctx: ProcCtx, args| match args.as_slice() {
                [version] if version == "--version" => ctx.write_out(b"1.5.32\n").unwrap(),
                [usage, format] if usage == "usage" && format == "--json" => {
                    if reads.fetch_add(1, Ordering::AcqRel) == 0 {
                        asked.send(()).unwrap();
                        kept.lock()
                            .unwrap()
                            .take()
                            .unwrap()
                            .recv_timeout(BOUND)
                            .unwrap();
                    }
                    ctx.exit(1);
                }
                [format, json, models]
                    if format == "--output-format" && json == "json" && models == "models" =>
                {
                    ctx.exit(1)
                }
                _ => {
                    panic!("a new Antigravity generation started with an unread ceiling: {args:?}")
                }
            }
        }),
    );
    let mut args = stop(&first);
    args["session"] = json!("new");
    args["client"] = json!("antigravity");
    let relaunch =
        tokio::spawn(async move { lead.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    question
        .recv_timeout(BOUND)
        .expect("the saved choice did not preflight");
    assert_eq!(
        core.db()
            .execute("DELETE FROM role_accounts WHERE role_id = ?1", [role])
            .unwrap(),
        1
    );
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    // The accidental second read must be outside the reader's one-millisecond floor.
    tokio::time::sleep(Duration::from_millis(20)).await;
    release.send(()).unwrap();
    let reply = relaunch.await.unwrap();
    assert_eq!(
        reads.load(Ordering::Acquire),
        1,
        "the new-session route asked for limits again after its preflight: {reply}"
    );
    assert_eq!(
        reply["error"]["details"]["reason"], "ceiling_unknown",
        "{reply}"
    );
    assert!(terminal_generation(&core, &first["terminal"], 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_dispatch_in_another_project_starts_while_antigravity_is_silent() {
    cross_project_dispatch(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_dispatch_in_another_project_starts_when_antigravity_answers() {
    cross_project_dispatch(false).await;
}

async fn cross_project_dispatch(silent: bool) {
    use super::{
        failed_answers::{agy, agy_usage},
        unseen_payer::{has_a_session, the_person_starts},
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (account, _, agy_launches) = agy(&core, &mut team.owner).await;
    let first = the_person_starts(
        &mut team.owner,
        &team.project,
        &agy_launches,
        (&account, false),
    )
    .await;
    has_a_session(&core, &account, &first["terminal"]).await;
    let mut resume_args = stop(&first);
    resume_args["session"] = json!("resume");
    let resumed = team
        .owner
        .mutation("agent.relaunch", resume_args, Uuid::now_v7())
        .await;
    let idle_agy = ok(&resumed);
    agy_launches.recv_timeout(BOUND).unwrap();
    plan(&core, &team.project, &[(&account, None)], &[], false);
    let first_task = team
        .assignment(idle_agy, "A task that waits for Antigravity")
        .await;
    let (mut lead, _) = core.capability(&team.lead_launch).await;

    // Each fixture project has its own Git common directory.
    let project = core.project("other-team");
    {
        // The shared Git stand-in only knows the first checkout. The second project
        // has an explicit task policy, so its tasks do not need to discover one from Git.
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut policy = store.task_policy(&team.project).unwrap().unwrap();
        policy.prefix = "OTHER".into();
        store.put_task_policy(&project, &policy).unwrap();
    }
    let claude = team.claude.clone();
    let mut owner = core.owner().await;
    core.launch(&mut owner, &project, &claude, "pm", "pm").await;
    let (other_lead, lead_launch) = core
        .launch(&mut owner, &project, &claude, "planner", "lead")
        .await;
    let mut other = Team {
        owner,
        project,
        claude,
        lead: other_lead,
        lead_launch,
    };
    let codex_launches = fake_codex(&core);
    let (_, worker, _) = other.codex(&core, &codex_launches).await;
    let (idle_codex, idle_launch) = other.resume(&worker, &codex_launches).await;
    let second_task = other
        .assignment(&idle_codex, "A task in the other project")
        .await;
    let task = second_task["task_id"].clone();

    let (asked, question) = mpsc::channel();
    let (release, kept) = mpsc::channel();
    let first_question = Mutex::new(Some((asked, kept)));
    let (started_agy, agy_starts) = mpsc::channel();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| match args.as_slice() {
            [version] if version == "--version" => ctx.write_out(b"1.5.32\n").unwrap(),
            [usage, format] if usage == "usage" && format == "--json" => {
                if let Some((asked, kept)) = first_question.lock().unwrap().take() {
                    asked.send(()).unwrap();
                    if silent && kept.recv_timeout(2 * BOUND).is_err() {
                        return;
                    }
                }
                ctx.write_out(&agy_usage()).unwrap();
            }
            _ => {
                let _ = started_agy.send(ctx.pid());
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let first_dispatch = dispatch(&mut lead, first_task).await;
    assert!(ok(&first_dispatch)["queued_dispatch"].is_object());
    question
        .recv_timeout(BOUND)
        .expect("the first project's queue did not ask Antigravity for usage");

    // The observation window fits inside the vendor timeout while the usage answer is parked.
    let mut last_queue = Value::Null;
    let started = tokio::time::timeout(BOUND, async {
        let response = dispatch(&mut other.owner, second_task).await;
        let op = ok(&response)["queued_dispatch"]["op_id"]
            .as_str()
            .expect("the other project's dispatch was not queued");
        loop {
            let detail = task_detail(&mut other.owner, &task).await;
            let queue = &detail["queued_dispatches"][0];
            assert_eq!(queue["op_id"], op);
            last_queue = queue.clone();
            if queue["state"] == "admitted" {
                if let Ok(launch) = codex_launches.try_recv() {
                    return (detail, launch);
                }
            } else {
                assert_eq!(queue["state"], "queued", "{detail}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if started.is_err() {
        eprintln!("Second queue entry while observing Antigravity (silent={silent}): {last_queue}");
    }
    if silent {
        release.send(()).unwrap();
    }

    let (detail, launch) = started.expect(if silent {
        "the other project's queued task did not start while Antigravity was silent"
    } else {
        "the other project's queued task did not start when Antigravity answered"
    });
    assert_ne!(launch.pid, idle_launch.pid);
    assert_eq!(launch.session, idle_launch.session);
    assert!(launch.args.last().unwrap().contains(BRIEF));
    let assignments = detail["assignments"].as_array().unwrap();
    let work: Vec<_> = assignments
        .iter()
        .filter(|assignment| assignment["purpose"] == "work")
        .collect();
    assert_eq!(work.len(), 1, "{detail}");
    assert_eq!(
        work[0]["id"],
        detail["queued_dispatches"][0]["assignment_id"]
    );
    assert!(codex_launches.try_recv().is_err());
    if !silent {
        agy_starts
            .recv_timeout(BOUND)
            .expect("the first project's task did not start after Antigravity answered");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_dispatches_two_queued_entries_in_order() {
    project_dispatch_order(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_recalled_while_its_project_is_waiting_never_starts() {
    project_dispatch_order(true).await;
}

async fn project_dispatch_order(recall: bool) {
    use super::{
        failed_answers::{agy, agy_usage},
        unseen_payer::{has_a_session, the_person_starts},
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (account, _, agy_launches) = agy(&core, &mut team.owner).await;
    let first = the_person_starts(
        &mut team.owner,
        &team.project,
        &agy_launches,
        (&account, false),
    )
    .await;
    has_a_session(&core, &account, &first["terminal"]).await;
    let mut args = stop(&first);
    args["session"] = json!("resume");
    let resumed = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    let first_idle = ok(&resumed);
    agy_launches.recv_timeout(BOUND).unwrap();

    let earlier_idle = if recall {
        let started = team
            .owner
            .mutation(
                "agent.start",
                json!({"project_id":team.project,"role":{"key":"earlier","title":"Earlier"},
                    "client":"antigravity","account_id":account.id,"cwd":{"kind":"project"},
                    "control":{"set":"worker"},"prompt":"Read the example"}),
                Uuid::now_v7(),
            )
            .await;
        let started = ok(&started);
        agy_launches.recv_timeout(BOUND).unwrap();
        has_a_session(&core, &account, &started["terminal"]).await;
        let mut args = stop(started);
        args["session"] = json!("resume");
        let resumed = team
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        agy_launches.recv_timeout(BOUND).unwrap();
        Some(ok(&resumed).clone())
    } else {
        None
    };

    let codex_launches = fake_codex(&core);
    let codex = Account::create_codex(&mut team.owner, "codex-one").await;
    codex.catalogue(&["gpt-6.2-sol"]);
    codex.reading(&core, 20, now() + 3_600_000);
    let mut idle = Vec::new();
    for key in ["recalled", "following"]
        .into_iter()
        .skip(usize::from(!recall))
    {
        let worker = start_codex(&mut team.owner, &team.project, &codex, key).await;
        let launch = codex_launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&codex, &launch);
        prove_codex(&core, &worker["terminal"], &launch, false).await;
        wait("the Codex worker can resume", || {
            (adapter(&core, &worker["terminal"])?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        idle.push(team.resume(&worker, &codex_launches).await);
    }
    let (last_idle, last_launch) = idle.pop().unwrap();
    let recalled_idle = idle.pop().map(|(role, _)| role);
    plan(
        &core,
        &team.project,
        &[(&account, None), (&codex, None)],
        &[],
        false,
    );

    let first_args = team.assignment(first_idle, "The first dispatch").await;
    let recalled_args = if let Some(role) = &recalled_idle {
        Some(team.assignment(role, "The recalled dispatch").await)
    } else {
        None
    };
    let last_args = team.assignment(&last_idle, "The last dispatch").await;
    let earlier_args = if let Some(role) = &earlier_idle {
        Some(team.assignment(role, "The preceding dispatch").await)
    } else {
        None
    };
    let first_task = first_args["task_id"].clone();
    let last_task = last_args["task_id"].clone();

    let (asked, question) = mpsc::channel();
    let (release, kept) = mpsc::channel();
    let kept = Mutex::new(kept);
    let questions = AtomicUsize::new(if recall { 2 } else { 1 });
    let (started, agy_starts) = mpsc::channel();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| match args.as_slice() {
            [version] if version == "--version" => ctx.write_out(b"1.5.32\n").unwrap(),
            [usage, format] if usage == "usage" && format == "--json" => {
                if questions
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                        left.checked_sub(1)
                    })
                    .is_ok()
                {
                    asked.send(()).unwrap();
                    if kept.lock().unwrap().recv_timeout(2 * BOUND).is_err() {
                        return;
                    }
                }
                ctx.write_out(&agy_usage()).unwrap();
            }
            _ => {
                started.send(ctx.pid()).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    if let Some(args) = earlier_args {
        let response = dispatch(&mut lead, args).await;
        assert!(ok(&response)["queued_dispatch"].is_object());
        question
            .recv_timeout(BOUND)
            .expect("the preceding dispatch did not park its project worker");
    }
    let response = dispatch(&mut lead, first_args).await;
    assert!(ok(&response)["queued_dispatch"].is_object());
    if !recall {
        question
            .recv_timeout(BOUND)
            .expect("the first dispatch did not ask Antigravity for usage");
    }

    let recalled = if let Some(args) = recalled_args {
        let task = args["task_id"].clone();
        let response = dispatch(&mut lead, args).await;
        let op = ok(&response)["queued_dispatch"]["op_id"]
            .as_str()
            .expect("the dispatch to recall was not queued")
            .to_owned();
        Some((task, op))
    } else {
        None
    };
    let response = dispatch(&mut team.owner, last_args).await;
    assert!(ok(&response)["queued_dispatch"].is_object());
    if let Some((task, op)) = &recalled {
        // All three entries were queued before the preceding worker could finish.
        release.send(()).unwrap();
        agy_starts
            .recv_timeout(BOUND)
            .expect("the preceding dispatch did not start");
        question
            .recv_timeout(BOUND)
            .expect("the worker did not park on the first of the collected entries");
        let reply = lead
            .mutation(
                "task.recall",
                json!({"queued_dispatch_id":op,"why":"Do not start this task"}),
                Uuid::now_v7(),
            )
            .await;
        ok(&reply);
        let detail = task_detail(&mut team.owner, task).await;
        assert_eq!(detail["queued_dispatches"][0]["state"], "withdrawn");
    } else {
        // Leave enough time for another sweep while the first dispatch is held.
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    let detail = task_detail(&mut team.owner, &last_task).await;
    assert_eq!(detail["queued_dispatches"][0]["state"], "queued");
    assert!(
        codex_launches.try_recv().is_err(),
        "a later dispatch started while the first was parked"
    );
    release.send(()).unwrap();

    agy_starts
        .recv_timeout(BOUND)
        .expect("the first dispatch did not start");
    launched(
        &codex_launches,
        &last_launch.session,
        "the last dispatch did not start",
    );
    tokio::time::timeout(BOUND, async {
        loop {
            let first_detail = task_detail(&mut team.owner, &first_task).await;
            let last_detail = task_detail(&mut team.owner, &last_task).await;
            if first_detail["queued_dispatches"][0]["state"] == "admitted"
                && last_detail["queued_dispatches"][0]["state"] == "admitted"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both dispatches did not settle");
    let dispatch_event = |task: &Value| {
        core.db()
            .query_row(
                "SELECT max(n) FROM task_events WHERE task_id = ?1 AND kind = 'dispatched'",
                [task.as_str().unwrap()],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert!(dispatch_event(&first_task) < dispatch_event(&last_task));
    if let (Some(role), Some((task, _))) = (recalled_idle, recalled) {
        let detail = task_detail(&mut team.owner, &task).await;
        assert_eq!(detail["queued_dispatches"][0]["state"], "withdrawn");
        assert!(terminal_generation(&core, &role["terminal"], 3).is_none());
    }
    assert!(
        codex_launches.try_recv().is_err(),
        "the recalled worker started"
    );
}

async fn antigravity_queued_dispatch(core: &Core, scene: AgyDispatch) {
    use super::{
        failed_answers::{agy, agy_usage},
        unseen_payer::{has_a_session, the_person_starts},
    };

    let mut team = Team::start(core).await;
    let (account, replies, launches) = agy(core, &mut team.owner).await;
    let first =
        the_person_starts(&mut team.owner, &team.project, &launches, (&account, false)).await;
    has_a_session(core, &account, &first["terminal"]).await;
    let mut args = stop(&first);
    args["session"] = json!("resume");
    let resumed = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    let idle = ok(&resumed);
    launches.recv_timeout(BOUND).unwrap();

    plan(core, &team.project, &[(&account, None)], &[], false);
    if matches!(scene, AgyDispatch::CreditsOn | AgyDispatch::SourceChanged) {
        fs::write(
            account.home.join("settings.json"),
            r#"{"useG1Credits":true}"#,
        )
        .unwrap();
    } else {
        replies.store(1, Ordering::Release);
    }
    let args = team.assignment(idle, "A task for the waiting worker").await;
    let task = args["task_id"].clone();
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let changed = if matches!(scene, AgyDispatch::SourceChanged) {
        let attached = terminal_call(
            &mut team.owner,
            "terminal.attach",
            json!({"terminal_id":idle["terminal"]["id"],"mode":"control"}),
        )
        .await;
        let (asked, question) = mpsc::channel();
        let (release, kept) = mpsc::channel();
        let kept = Mutex::new(Some(kept));
        core.machine.register_program(
            core.root.path().join("bin/agy"),
            Arc::new(move |ctx: ProcCtx, args| match args.as_slice() {
                [version] if version == "--version" => ctx.write_out(b"1.5.32\n").unwrap(),
                [usage, format] if usage == "usage" && format == "--json" => {
                    if let Some(kept) = kept.lock().unwrap().take() {
                        asked.send(()).unwrap();
                        kept.recv_timeout(BOUND).unwrap();
                    }
                    ctx.write_out(&agy_usage()).unwrap();
                }
                _ => panic!("the changed source launched: {args:?}"),
            }),
        );
        Some((attached, question, release))
    } else {
        None
    };
    let response = if matches!(scene, AgyDispatch::SilentPerson) {
        dispatch(&mut team.owner, args).await
    } else {
        dispatch(&mut lead, args).await
    };
    let queue = &ok(&response)["queued_dispatch"];
    let op = queue["op_id"].as_str().expect("dispatch was not queued");
    if let Some((attached, question, release)) = changed {
        question
            .recv_timeout(BOUND)
            .expect("the queued dispatch asked for billing");
        terminal_call(
            &mut team.owner,
            "terminal.input",
            json!({"stream":attached["stream"],"expect_generation":idle["terminal"]["generation"],
                "data":"VW5zZW50IHRleHQ="}),
        )
        .await;
        release.send(()).unwrap();
    }
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let dispatch = wait("the queued dispatch was decided", || {
        shared
            .lock()
            .unwrap()
            .task_dispatches(task.as_str().unwrap())
            .unwrap()
            .into_iter()
            .find(|entry| {
                entry.op_id == op
                    && (entry.state != crate::wire::tasks::TaskDispatchQueueState::Queued
                        || entry.reason
                            == Some(crate::wire::tasks::TaskDispatchQueueReason::ApprovalPending))
            })
    })
    .await;

    let approval_list = team
        .owner
        .req("control.approval.list", json!({"project_id":team.project}))
        .await;
    let approval = ok(&approval_list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch");
    assert!(
        launches.try_recv().is_err(),
        "a task went out without consent"
    );
    assert!(terminal_generation(core, &first["terminal"], 3).is_none());

    match scene {
        AgyDispatch::SilentLead => {
            let approval = approval.unwrap_or_else(|| {
                panic!("no payer request in the waiting list: {approval_list}; {dispatch:?}")
            });
            assert_eq!(approval["reasons"], json!(["payer_unknown"]));
            assert_eq!(approval["subject"]["terms"]["account_id"], account.id);
            assert_eq!(
                dispatch.state,
                crate::wire::tasks::TaskDispatchQueueState::Queued
            );
            let mail = lead
                .req(
                    "mail.list",
                    json!({
                        "project_id":team.project,
                        "task_id":task,
                        "holder":{"kind":"role","role_id":team.lead["role"]["id"]},
                    }),
                )
                .await;
            let notes = ok(&mail)["messages"].as_array().unwrap();
            assert!(
                notes.iter().any(|message| {
                    message["id"] == approval["id"]
                        && message["text"]
                            .as_str()
                            .is_some_and(|text| text.contains("needs a person to approve"))
                }),
                "the lead was not told that a person has to answer: {mail}"
            );

            let decided = team
                .owner
                .req(
                    "control.approval.decide",
                    json!({"approval_id":approval["id"],"decision":"approve"}),
                )
                .await;
            assert_eq!(ok(&decided)["approval"]["state"], "approved");
            launches
                .recv_timeout(BOUND)
                .expect("the approved task did not start");
            wait("the approved dispatch starts the third generation", || {
                terminal_generation(core, &first["terminal"], 3)
            })
            .await;
            let binding = shared
                .lock()
                .unwrap()
                .claude_account(first["terminal"]["id"].as_str().unwrap(), 3)
                .unwrap()
                .unwrap();
            assert_eq!(binding.account_id, account.id);
            let detail = task_detail(&mut lead, &task).await;
            assert_eq!(detail["queued_dispatches"][0]["state"], "admitted");
        }
        AgyDispatch::CreditsOn | AgyDispatch::SourceChanged | AgyDispatch::SilentPerson => {
            let reason = match scene {
                AgyDispatch::CreditsOn => "metered",
                AgyDispatch::SourceChanged => "changed",
                _ => "antigravity_subscription_unverified",
            };
            let actual = dispatch
                .error
                .as_ref()
                .and_then(|error| error.details.get("reason"))
                .and_then(Value::as_str);
            assert_eq!(actual, Some(reason), "{dispatch:?}");
            assert!(
                approval.is_none(),
                "the dispatch must stay refused: {approval_list}"
            );
            if matches!(scene, AgyDispatch::SilentPerson) {
                assert_eq!(replies.load(Ordering::Acquire), 11, "ten unanswered reads");
                let detail = task_detail(&mut team.owner, &task).await;
                assert_eq!(detail["queued_dispatches"][0]["state"], "refused");
                assert_eq!(
                    detail["queued_dispatches"][0]["error"]["details"]["reason"],
                    reason
                );
            } else {
                let mail = lead
                    .req(
                        "mail.list",
                        json!({
                            "project_id":team.project,
                            "task_id":task,
                            "holder":{"kind":"role","role_id":team.lead["role"]["id"]},
                        }),
                    )
                    .await;
                let notice = ok(&mail)["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|message| message.get("notice"))
                    .find(|notice| {
                        notice["queued_dispatch_id"] == op && notice["result"] == "refused"
                    })
                    .unwrap_or_else(|| panic!("no refusal notice for the dispatcher: {mail}"));
                assert_eq!(notice["error"]["details"]["reason"], reason, "{notice}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_resume_reads_the_unread_dispatch_of_its_open_assignment() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_turn(&core, &account, &worker, &first, "task_started").await;
    let args = team.assignment(&worker, "Existing assignment").await;
    let response = dispatch(&mut team.owner, args).await;
    let assignment = &ok(&response)["assignment_id"];
    assert!(assignment.is_string(), "{response}");
    codex_turn(&core, &account, &worker, &first, "task_complete").await;
    let stuck = stop(&worker);
    let stopped = team
        .owner
        .mutation("agent.stop", stuck, Uuid::now_v7())
        .await;
    ok(&stopped);
    let (_, resumed) = team.resume(&worker, &launches).await;
    assert_eq!(resumed.session, first.session);
    assert!(
        resumed
            .args
            .last()
            .unwrap()
            .contains(&crate::agents::open_wait::read_mail(1)),
        "resume did not tell Codex to read the dispatch of its open assignment: {:?}",
        resumed.args
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_unread_dispatch_resume_uses_the_same_codex_account_in_a_planned_project() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_turn(&core, &account, &worker, &first, "task_started").await;
    let current = team
        .assignment(&worker, "Existing assignment in a planned project")
        .await;
    let response = dispatch(&mut team.owner, current).await;
    let assignment = ok(&response)["assignment_id"].as_str().unwrap();
    codex_turn(&core, &account, &worker, &first, "task_complete").await;

    // Re-create an unread letter that lay beside the older core's bare resume.
    let mark = "UPDATE messages SET state = ?1
                WHERE json_extract(notice, '$.event') = 'dispatched'
                  AND json_extract(notice, '$.assignment_id') = ?2";
    assert_eq!(
        core.db().execute(mark, ["delivered", assignment]).unwrap(),
        1
    );
    let (idle, reopened) = team.resume(&worker, &launches).await;
    assert_eq!(reopened.session, first.session);
    assert_eq!(core.db().execute(mark, ["queued", assignment]).unwrap(), 1);
    plan(&core, &team.project, &[(&account, None)], &[], false);

    let other = team.assignment(&idle, "A second assignment").await;
    let response = dispatch(&mut team.owner, other).await;
    assert_eq!(response["error"]["code"], "role_busy", "{response}");
    assert_eq!(
        response["error"]["details"]["resume_only"], true,
        "{response}"
    );
    assert_eq!(
        response["error"]["details"]["resume_role"], idle["role"]["key"],
        "{response}"
    );
    let mut args = stop(&idle);
    args["session"] = json!("resume");
    let answer = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert!(
        answer["result"]["terminal"].is_object(),
        "the resume offered for the unread dispatch must succeed with an account plan: {answer}"
    );
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, first.session);
    assert!(
        resumed
            .args
            .last()
            .unwrap()
            .contains(&crate::agents::open_wait::read_mail(1))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pristine_codex_resume_needs_no_default_account() {
    pristine_codex_resume_with_a_plan(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pristine_codex_resume_does_not_ask_approval_on_the_other_default_account() {
    pristine_codex_resume_with_a_plan(true).await;
}

async fn pristine_codex_resume_with_a_plan(other_is_default: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (source, worker, first) = team.codex(&core, &launches).await;
    let (pristine, _) = team.resume(&worker, &launches).await;
    let other = Account::create_codex(&mut team.owner, "codex-other").await;
    // A primary Codex entry would win over either client default in accounts::select.
    plan(&core, &team.project, &[], &[&source, &other], false);
    source.reading(&core, 20, now() + 60 * 60_000);
    other.reading(&core, 20, now() + 60 * 60_000);
    let role = worker["role"]["id"].as_str().unwrap();
    // Roles started by the plan have no saved account choice.
    let db = core.db();
    db.execute("DELETE FROM role_accounts WHERE role_id = ?1", [role])
        .unwrap();
    if other_is_default {
        ok(&team
            .owner
            .req("account.set_default", json!({"account_id":other.id}))
            .await);
    } else {
        db.execute(
            "UPDATE accounts SET is_default = 0 WHERE id IN (?1, ?2)",
            [&source.id, &other.id],
        )
        .unwrap();
    }
    let mut args = stop(&pristine);
    args["session"] = json!("resume");
    let response = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert_eq!(
        response["result"]["terminal"]["generation"], 3,
        "approval must use the account of the session that resumes: {response}"
    );
    let resumed = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(resumed.session, first.session);
    let shared = core.service().store_handle().unwrap();
    let terminal = response["result"]["terminal"]["id"].as_str().unwrap();
    let binding = shared
        .lock()
        .unwrap()
        .claude_account(terminal, 3)
        .unwrap()
        .unwrap();
    assert_eq!(binding.account_id, source.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_keeps_its_unread_task_at_its_own_limit_on_resume() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let reset = now() + 60 * 60_000;
    account.reading(&core, 100, reset);
    let args = team
        .assignment(&worker, "Dispatch to Codex at its limit")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    assert!(launches.try_recv().is_err());

    let (held, launch) = team.resume(&worker, &launches).await;
    assert_eq!(launch.session, first.session);
    assert_eq!(
        launch.args.last(),
        Some(&first.session),
        "Codex must receive no first prompt at its limit: {:?}",
        launch.args
    );
    assert_eq!(
        held["unread_dispatch_after_reset"],
        json!({"by_itself":false,"at":timestamp(reset)})
    );
    assert_eq!(
        adapter(&core, &held["terminal"]).unwrap()["binding"]["state"],
        "at_limit"
    );
    assert_one_letter(&core, &held);

    // Let the announced date pass without a new reading. The saved limit of the role, and
    // not a hook from the new Codex process, is the evidence for this resume.
    let at = now() - 60_000;
    let shared = core.service().store_handle().unwrap();
    {
        let _store = shared.lock().unwrap();
        let db = core.db();
        let terminal = held["terminal"]["id"].as_str().unwrap();
        let change = "UPDATE generations SET launch = json_set(launch,
                      '$.adapter.carried_limit.resets_at', ?2, '$.adapter.binding.limit.resets_at', ?3)
                      WHERE terminal_id = ?1 AND n = 2";
        assert_eq!(
            db.execute(change, params![terminal, at, timestamp(at)])
                .unwrap(),
            1
        );
        db.execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    }
    let (continued, launch) = team.resume(&held, &launches).await;
    assert_eq!(launch.session, first.session);
    let line = launch.args.last().unwrap();
    assert!(
        line.starts_with("adehq: ") && line.contains("ade mail inbox"),
        "{line}"
    );
    assert_eq!(launch.args.iter().filter(|arg| *arg == "--").count(), 1);
    assert!(continued["unread_dispatch_after_reset"].is_null());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_does_not_keep_mail_unread_for_a_limit_from_an_older_rollout_turn() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_reaches_limit(&core, &account, &worker, &first).await;

    let (newer, resumed) = team.resume(&worker, &launches).await;
    assert_eq!(resumed.session, first.session);
    assert!(adapter(&core, &newer["terminal"]).unwrap()["carried_limit"].is_null());
    prove_codex(&core, &newer["terminal"], &resumed, true).await;
    // SessionStart is from this generation, while the rollout still ends at the earlier limit.
    tokio::time::sleep(Duration::from_secs(1)).await;
    account.reading(&core, 100, now() + 60 * 60_000);
    let args = team
        .assignment(&newer, "Dispatch after an older Codex limit")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");

    let (continued, launch) = team.resume(&newer, &launches).await;
    assert_eq!(launch.session, first.session);
    assert!(
        launch.args.last().unwrap().contains("ade mail inbox"),
        "an old rollout must not keep the new generation's task unread: {:?}",
        launch.args
    );
    assert!(continued["unread_dispatch_after_reset"].is_null());
}

async fn codex_reaches_limit(core: &Core, account: &Account, worker: &Value, launch: &Launch) {
    codex_turn(core, account, worker, launch, "task_started").await;
    let rollout = account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let mut file = fs::OpenOptions::new().append(true).open(rollout).unwrap();
    let stopped = json!({"type":"event_msg","timestamp":timestamp(now()),
        "payload":{"type":"task_complete","turn_id":"fixture-turn",
            "error":{"codex_error_info":"usage_limit_exceeded"}}});
    writeln!(file, "{stopped}").unwrap();
    wait("Codex reports its limit", || {
        (adapter(core, &worker["terminal"])?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
}

async fn a_codex_move_refuses_separate_history(configure_source: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let source = Account::create_codex(&mut owner, "source").await;
    let target = Account::create_codex(&mut owner, "target").await;
    source.catalogue(&["gpt-6.2-sol"]);
    target.catalogue(&["gpt-6.2-sol"]);
    let started = start_codex(&mut owner, &project, &source, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&source, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    codex_reaches_limit(&core, &source, &started, &launch).await;

    let configured = if configure_source { &source } else { &target };
    // A top-level setting must precede any tables already in the fixture config.
    let file = configured.home.join("config.toml");
    let original = fs::read_to_string(&file).unwrap();
    fs::write(file, format!("sqlite_home = 'separate-state'\n{original}")).unwrap();
    super::paid_sign_in::trust_hooks(&core, &target);
    target.reading(&core, 20, now() + FIVE_HOURS);
    source.reading(&core, 100, now() + FIVE_HOURS);

    let args = json!({"terminal_id":terminal["id"], "expect_generation":terminal["generation"],
        "to_account_id":target.id});
    let preview = owner.req("account.move.preview", args.clone()).await;
    let response = owner.mutation("account.move", args, Uuid::now_v7()).await;
    assert_eq!(
        ok(&preview)["billing_route_verified"],
        false,
        "a move with separate SQLite history must be unverified: preview {preview}, move {response}"
    );
    assert_eq!(
        response["error"]["code"], "move_not_supported",
        "{response}"
    );
    assert_eq!(
        response["error"]["details"]["reason"], "plain_home",
        "{response}"
    );
    assert!(
        move_states(&core, terminal).is_empty(),
        "a move was recorded"
    );
    assert!(launches.try_recv().is_err(), "Codex launched on the target");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_move_refuses_a_separate_sqlite_home_on_the_source() {
    a_codex_move_refuses_separate_history(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_move_refuses_a_separate_sqlite_home_on_the_target() {
    a_codex_move_refuses_separate_history(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_on_a_closed_task_does_not_block_the_next_dispatch() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_turn(&core, &account, &worker, &first, "task_started").await;
    let previous = team.assignment(&worker, "A task about to be closed").await;
    let prior_task = previous["task_id"].clone();
    ok(&dispatch(&mut team.owner, previous).await);
    let (mut sender, _) = core.capability(&first).await;
    let question = sender
        .mutation(
            "mail.send",
            json!({"project_id":team.project,"task_id":prior_task,"kind":"question",
            "to":{"kind":"role","role_id":team.lead["role"]["id"]},"text":"Which table?"}),
            Uuid::now_v7(),
        )
        .await;
    let id = ok(&question)["message"]["id"].as_str().unwrap();
    let closed = team
        .owner
        .mutation(
            "task.close",
            json!({"task_id":prior_task,"outcome":"abandoned","withdraw":true}),
            Uuid::now_v7(),
        )
        .await;
    ok(&closed);
    let unanswered: bool = core
        .db()
        .query_row(
            "SELECT answered_at IS NULL AND state <> 'failed' FROM messages WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(unanswered, "the earlier question must remain unanswered");

    codex_turn(&core, &account, &worker, &first, "task_complete").await;
    let (idle, _) = team.resume(&worker, &launches).await;
    let next = team
        .assignment(&idle, "A different task after the close")
        .await;
    let response = dispatch(&mut team.owner, next).await;
    assert!(
        response["result"]["queued_dispatch"].is_object(),
        "the closed task's unanswered question must not block dispatch: {response}"
    );
    launched(&launches, &first.session, "the next task did not launch");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_for_lead_starts_an_idle_lead_with_the_task() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let account = Account::create_codex(&mut team.owner, "codex-lead").await;
    account.catalogue(&["gpt-6.2-sol"]);
    let started = team
        .owner
        .mutation(
            "agent.start",
            json!({"project_id":team.project,"role":{"key":"codex-lead","title":"Codex lead"},
            "client":"codex","account_id":account.id,"model":"gpt-6.2-sol","effort":"high",
            "cwd":{"kind":"project"},"control":{"set":"lead"},"prompt":"Fixture brief"}),
            Uuid::now_v7(),
        )
        .await;
    let lead = ok(&started);
    let first = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &first);
    prove_codex(&core, &lead["terminal"], &first, false).await;
    wait("the lead has a resumable rollout", || {
        (adapter(&core, &lead["terminal"])?["binding"]["session"]["resumable"] == true)
            .then_some(())
    })
    .await;
    let (idle, _) = team.resume(lead, &launches).await;
    let created = team
        .owner
        .mutation(
            "task.create",
            json!({"project_id":team.project,"title":"Assign to another lead","kind":"routine"}),
            Uuid::now_v7(),
        )
        .await;
    let args = json!({"task_id":ok(&created)["task"]["id"],"purpose":"lead","note":BRIEF,
        "to":{"kind":"role","role_id":idle["role"]["id"]}});
    let response = dispatch(&mut team.owner, args).await;
    assert_eq!(
        response["result"]["queued_dispatch"]["purpose"], "lead",
        "a task for an idle lead must use the dispatch queue: {response}"
    );
    launched(
        &launches,
        &first.session,
        "the lead did not resume with the task",
    );
    assert_no_letter(&core, &idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unchosen_paid_account_in_a_plan_keeps_the_assignment_as_mail() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&worker, &launches).await;
    plan(&core, &team.project, &[(&account, None)], &[], false);
    core.db()
        .execute(
            "DELETE FROM role_accounts WHERE role_id = ?1",
            [worker["role"]["id"].as_str().unwrap()],
        )
        .unwrap();
    let updated = team
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":"api_key","overage":"unknown"}),
        )
        .await;
    ok(&updated);
    let args = team
        .assignment(&idle, "An idle source the plan did not choose")
        .await;
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let response = dispatch(&mut lead, args).await;
    let result = ok(&response);
    assert!(
        result["assignment_id"].is_string() && result["unread_dispatch"].is_object(),
        "dispatch must assign the task as unread mail on an unchosen paid source: {response}"
    );
    assert_eq!(result["unread_dispatch"]["resume"], false);
    assert!(result["queued_dispatch"].is_null());
    assert_one_letter(&core, &idle);
    assert!(terminal_generation(&core, &idle["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_takes_the_dispatch_without_an_unread_warning() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_turn(&core, &account, &worker, &first, "task_started").await;
    codex_turn(&core, &account, &worker, &first, "task_complete").await;
    let service = core.service();
    let caller = crate::ipc::Caller::Role {
        role_id: worker["role"]["id"].as_str().unwrap().into(),
        terminal_id: worker["terminal"]["id"].as_str().unwrap().into(),
        generation: 1,
        seat: crate::wire::control::ControlSet::Worker,
    };
    let waits = serde_json::from_value(json!({"for":[{"kind":"mail"}],"wait_ms":20_000})).unwrap();
    let open = crate::tasks::wait::prepare(&service, &caller, &waits).unwrap();
    let args = team
        .assignment(&worker, "The open wait takes this task")
        .await;
    let response = dispatch(&mut team.owner, args).await;
    let result = ok(&response);
    assert!(result["assignment_id"].is_string());
    assert!(result["unread_dispatch"].is_null(), "{response}");
    let (connection, _abort) = service.hub.attach();
    let (answer, _) = open.finish(connection).await.unwrap();
    assert_eq!(answer.messages.len(), 1);
    assert!(answer.messages[0].text.contains(BRIEF));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unread_dispatch_notice_uses_the_migrated_role_title() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, launch) = team.codex(&core, &launches).await;
    core.db()
        .execute(
            "UPDATE roles SET title = 'Лид', legacy_title = 'Lead 2' WHERE id = ?1",
            [worker["role"]["id"].as_str().unwrap()],
        )
        .unwrap();
    codex_turn(&core, &account, &worker, &launch, "task_started").await;
    codex_turn(&core, &account, &worker, &launch, "task_complete").await;
    let args = team
        .assignment(&worker, "Dispatch after a Codex turn")
        .await;
    let response = dispatch(&mut team.owner, args).await;
    let unread = &ok(&response)["unread_dispatch"];
    assert_eq!(unread["role"], worker["role"]["key"], "{response}");
    assert_eq!(unread["title"], "Lead 2", "{response}");
}
