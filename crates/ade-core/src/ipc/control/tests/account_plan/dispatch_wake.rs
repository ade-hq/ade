//! Dispatch through the real core with fake vendor processes.
use std::io::Write as _;

use super::*;

mod failed_read;
mod in_settings;
mod late_press;
mod restored_key;
mod stop_after_question;

const BRIEF: &str = "Check the example and write the findings";

pub(super) struct Team {
    pub(super) owner: Client,
    pub(super) project: String,
    claude: String,
    pm_launch: Launch,
    lead: Value,
    lead_launch: Launch,
}

impl Team {
    pub(super) async fn start(core: &Core) -> Self {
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
        let (_, pm_launch) = core.launch(&mut owner, &project, &claude, "pm", "pm").await;
        let (lead, lead_launch) = core
            .launch(&mut owner, &project, &claude, "planner", "lead")
            .await;
        Self {
            owner,
            project,
            claude,
            pm_launch,
            lead,
            lead_launch,
        }
    }

    pub(super) async fn assignment(&mut self, target: &Value, title: &str) -> Value {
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

    async fn resume_with_full_limit_confirmation(
        &mut self,
        role: &Value,
        account: &Account,
        launches: &mpsc::Receiver<Launch>,
    ) -> (Value, Launch) {
        let mut args = stop(role);
        args["session"] = json!("resume");
        let refused = self
            .owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        let details = &refused["error"]["details"];
        assert_eq!(refused["error"]["admitted"], false, "{refused}");
        assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
        assert_eq!(details["account_id"], account.id, "{refused}");
        let offer = &details["confirm_full_limit"];
        assert!(offer["read_at"].is_string(), "{refused}");
        assert_eq!(offer["may_charge_extra"], true, "{refused}");
        assert!(launches.try_recv().is_err(), "started before confirmation");

        args["confirm_full_limit"] =
            json!({"read_at":offer["read_at"],"confirm_extra_charge":true});
        args["expect_account_id"] = details["account_id"].clone();
        let resumed = self
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        let resumed = ok(&resumed).clone();
        let launch = launches.recv_timeout(BOUND).unwrap();
        assert!(launches.try_recv().is_err(), "confirmation started twice");
        (resumed, launch)
    }

    async fn resume_with_unknown_limit_confirmation(
        &mut self,
        role: &Value,
        account: &Account,
        launches: &mpsc::Receiver<Launch>,
    ) -> (Value, Launch) {
        let mut args = stop(role);
        args["session"] = json!("resume");
        let refused = self
            .owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        let details = &refused["error"]["details"];
        assert_eq!(refused["error"]["admitted"], false, "{refused}");
        assert_eq!(details["reason"], "vendor_limit_unknown", "{refused}");
        assert_eq!(details["account_id"], account.id, "{refused}");
        let offer = &details["confirm_unknown_limit"];
        assert!(offer["offer_id"].is_string(), "{refused}");
        assert_eq!(offer["may_charge_extra"], true, "{refused}");
        assert!(launches.try_recv().is_err(), "started before confirmation");

        args["confirm_unknown_limit"] =
            json!({"offer_id":offer["offer_id"],"confirm_extra_charge":true});
        args["expect_account_id"] = details["account_id"].clone();
        let resumed = self
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
        let resumed = ok(&resumed).clone();
        let launch = launches.recv_timeout(BOUND).unwrap();
        assert!(launches.try_recv().is_err(), "confirmation started twice");
        (resumed, launch)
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

pub(super) async fn terminal_call(window: &mut Client, op: &str, args: Value) -> Value {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_assignment_to_a_brought_back_codex_checks_the_adopted_threads_payer() {
    for provider in ["openai", "local-ollama"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut team = Team::start(&core).await;
        let account =
            Account::register(&core, &mut team.owner, "added", AccountClient::Codex, false).await;
        account.catalogue(&["gpt-6.2-sol"]);
        let first = start_codex(&mut team.owner, &team.project, &account, "worker").await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &first["terminal"], &launch, false).await;
        wait("the adopted Codex thread can be resumed", || {
            (adapter(&core, &first["terminal"])?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        let (idle, resumed) = team.resume(&first, &launches).await;
        assert_eq!(resumed.session, launch.session);
        super::shared_codex_home::put_thread(
            &account.home.join("state_5.sqlite"),
            &launch.session,
            provider,
        );
        super::payer_files::only_brought_back(&core, &idle["terminal"]);
        let args = team
            .assignment(&idle, "Assignment after reopening the window")
            .await;
        let (mut lead, _) = core.capability(&team.lead_launch).await;
        let response = dispatch(&mut lead, args).await;
        let result = ok(&response);

        if provider == "openai" {
            assert!(result["queued_dispatch"].is_object(), "{response}");
            let next = launched(
                &launches,
                &resumed.session,
                "the assignment did not reach Codex",
            );
            assert_ne!(next.pid, resumed.pid);
            assert_no_letter(&core, &idle);
        } else {
            assert!(
                result["assignment_id"].is_string() && result["unread_dispatch"].is_object(),
                "the assignment must stay as a letter on the unproven thread: {response}"
            );
            assert_eq!(result["unread_dispatch"]["resume"], false, "{response}");
            assert!(result["queued_dispatch"].is_null(), "{response}");
            assert_one_letter(&core, &idle);
            assert!(launches.try_recv().is_err());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dispatch_cannot_wake_a_role_on_an_owned_key_without_a_limit() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&first, &launches).await;
    super::key_without_limit::mark_key_without_limit(&core, &account);
    let args = team.assignment(&idle, "Keep the task as mail").await;
    let response = dispatch(&mut team.owner, args).await;
    assert_unread_without_resume(&response);
    assert!(response["result"]["queued_dispatch"].is_null());
    assert_one_letter(&core, &idle);
    assert!(terminal_generation(&core, &idle["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_dispatch_refuses_the_key_linked_before_its_attempt() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&first, &launches).await;
    let args = team.assignment(&idle, "Link a key after dispatch").await;
    let task = args["task_id"].clone();

    // Dispatch can journal the request while the worker's next launch is held here.
    let operations = core.service().pty.project_role_operations(&team.project);
    let (ready, held) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let lock = tokio::task::spawn_blocking(move || {
        let _guard = operations.lock().unwrap();
        ready.send(()).unwrap();
        let _ = released.blocking_recv();
    });
    held.await.unwrap();
    let response = dispatch(&mut team.owner, args).await;
    let queue = &ok(&response)["queued_dispatch"];
    assert_eq!(queue["state"], "queued");
    let queue_id = queue["op_id"].clone();
    super::key_without_limit::mark_key_without_limit(&core, &account);
    release.send(()).unwrap();
    lock.await.unwrap();

    let detail = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut team.owner, &task).await;
            let entry = &detail["queued_dispatches"][0];
            assert_eq!(entry["op_id"], queue_id);
            if entry["state"] != "queued" {
                return detail;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the queued dispatch must settle");
    let entry = &detail["queued_dispatches"][0];
    assert_eq!(entry["state"], "refused");
    assert_eq!(entry["error"]["code"], "account_unusable");
    assert_eq!(entry["error"]["details"]["reason"], "key_spending_off");
    assert_eq!(entry["error"]["details"]["account_id"], account.id);
    assert_eq!(
        detail["holder"]["holder"]["role_id"],
        team.lead["role"]["id"]
    );
    assert!(terminal_generation(&core, &idle["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
    assert_no_letter(&core, &idle);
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
async fn the_codex_preview_omits_the_payer_for_a_pending_session_with_a_draft() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, original) = team.codex(&core, &launches).await;
    let (resumed, launch) = team.resume(&first, &launches).await;
    assert_eq!(launch.session, original.session);
    super::shared_codex_home::put_thread(
        &account.home.join("state_5.sqlite"),
        &original.session,
        "local-ollama",
    );

    let terminal = &resumed["terminal"];
    let attached = terminal_call(
        &mut team.owner,
        "terminal.attach",
        json!({"terminal_id":terminal["id"],"mode":"control"}),
    )
    .await;
    // The unsent draft rules out a pristine resume without verifying the session.
    terminal_call(
        &mut team.owner,
        "terminal.input",
        json!({"stream":attached["stream"],"expect_generation":terminal["generation"],
            "data":"VW5zZW50IHRleHQ="}),
    )
    .await;
    terminal_call(
        &mut team.owner,
        "terminal.detach",
        json!({"stream":attached["stream"]}),
    )
    .await;

    let role = resumed["role"]["id"].as_str().unwrap();
    let pending = core
        .service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .role(role)
        .unwrap()
        .unwrap()
        .session
        .unwrap();
    assert_eq!(pending.id.as_deref(), Some(launch.session.as_str()));
    assert_eq!(
        pending.verification,
        crate::wire::agents::AdapterVerification::Pending
    );

    let mut picker = directory_test_picker(&core).await;
    let response = picker
        .req(
            "account.resolve",
            json!({"project_id":team.project,"role_id":role,
                "client":"codex","account_id":account.id}),
        )
        .await;
    let preview = ok(&response);
    assert_eq!(preview["binding"]["account_id"], account.id);
    assert!(
        preview.get("paid_elsewhere").is_none(),
        "the pending session with an unsent draft cannot be resumed now: {response}"
    );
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

    let (held, launch) = team
        .resume_with_full_limit_confirmation(&worker, &account, &launches)
        .await;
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
    let line = first_message(&launch).unwrap();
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

    // End the real stop before testing whether its old rollout can create another one.
    let after_stop = now();
    wait("room is sampled after the real stop", || {
        (now() > after_stop).then_some(())
    })
    .await;
    account.reading(&core, 20, now() + 60 * 60_000);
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

    let (continued, launch) = team
        .resume_with_full_limit_confirmation(&newer, &account, &launches)
        .await;
    assert_eq!(launch.session, first.session);
    assert!(
        first_message(&launch).unwrap().contains("ade mail inbox"),
        "an old rollout must not keep the new generation's task unread: {:?}",
        launch.args
    );
    assert!(continued["unread_dispatch_after_reset"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_resume_at_its_limit_with_a_late_account_answer() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let armed = Arc::new(AtomicBool::new(false));
    let hold_once = armed.clone();
    let (asked, first_question) = mpsc::channel();
    let (release, held_answer) = mpsc::channel();
    let held_answer = Mutex::new(held_answer);
    let released = AtomicBool::new(false);
    let launches = fake_codex_with_requests(&core, move |ctx, method| {
        if method != "account/rateLimits/read" {
            return;
        }
        if hold_once.swap(false, Ordering::SeqCst) {
            asked.send(now()).unwrap();
            held_answer.lock().unwrap().recv_timeout(BOUND).unwrap();
            released.store(true, Ordering::SeqCst);
        } else if released.load(Ordering::SeqCst) {
            // The account clock can ask again before the test thread joins the held reader.
            let home = ctx.environment().get(OsStr::new("CODEX_HOME")).unwrap();
            fs::write(Path::new(home).join(TELLS_NO_LIMITS), "").unwrap();
        }
    });
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    wait("the fixture account can be read again", {
        let at = now();
        move || (now() > at).then_some(())
    })
    .await;
    armed.store(true, Ordering::SeqCst);
    let reader = service.clone();
    let id = account.id.clone();
    let reading = std::thread::spawn(move || reader.read_account_limits(&id).unwrap());
    let question = first_question.recv_timeout(BOUND).unwrap();
    wait("the question predates the limit", || {
        (now() > question).then_some(())
    })
    .await;

    codex_reaches_limit(&core, &account, &worker, &first).await;
    let stopped = adapter(&core, &worker["terminal"]).unwrap();
    let stop = parse_limit_timestamp(stopped["binding"]["state_since"].as_str().unwrap()).unwrap();
    assert!(question < stop, "the held question must precede the stop");
    let reset = now() + 60 * 60_000;
    let full_at = now();
    let shared = service.store_handle().unwrap();
    {
        let store = shared.lock().unwrap();
        account.write_reading(&core, 100, reset, full_at);
        let full = store
            .account(&account.id)
            .unwrap()
            .unwrap()
            .account
            .limits
            .unwrap();
        assert_eq!(
            full.windows[0]
                .used_percent
                .as_ref()
                .and_then(|value| value.as_u64()),
            Some(100)
        );
    }
    wait("the full reading predates the released answer", || {
        (now() > full_at).then_some(())
    })
    .await;
    release.send(()).unwrap();
    let answered = reading.join().unwrap().reading.unwrap();
    {
        let store = shared.lock().unwrap();
        let saved_at = store.limits_stored_at(&account.id).unwrap().unwrap();
        let asked_at = store.limits_asked_at(&account.id).unwrap().unwrap();
        let window = &answered.windows[0];
        println!(
            "ADE996 forced order question={question} stop={stop} full_at={full_at} saved_at={saved_at} asked_at={asked_at} read_at={} used_percent={:?} reached={}",
            answered.read_at, window.used_percent, window.reached
        );
    }

    let args = team
        .assignment(&worker, "Dispatch to Codex at its limit")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    assert!(launches.try_recv().is_err());

    let (_, launch) = team
        .resume_with_full_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_eq!(launch.session, first.session);
    assert_eq!(
        launch.args.last(),
        Some(&first.session),
        "Codex must receive no first prompt at its limit: {:?}",
        launch.args
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_brings_held_mail_on_a_yes_and_later_mail_needs_room() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let launches = fake_codex_with(
        &core,
        |_, _| {},
        RebootCodexProcesses::observe(&core).on_launch(),
    );
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let stop = adapter(&core, &worker["terminal"]).unwrap();
    let since = parse_limit_timestamp(stop["binding"]["state_since"].as_str().unwrap()).unwrap();
    let shared = core.service().store_handle().unwrap();
    {
        let _store = shared.lock().unwrap();
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
    }
    // Set up the worker as standing so the hand-in keeps its generation running.
    // Otherwise the lifecycle stop queues the next dispatch before it can deliver a letter.
    {
        let _store = shared.lock().unwrap();
        let updated = core
            .db()
            .execute(
                r#"UPDATE roles SET standing = '{"area":"design","reason":"router"}' WHERE id = ?1"#,
                [worker["role"]["id"].as_str().unwrap()],
            )
            .unwrap();
        assert_eq!(updated, 1);
    }

    let args = team.assignment(&worker, "Deliver after the limit").await;
    let first_task = args["task_id"].clone();
    assert!(ok(&dispatch(&mut team.owner, args).await)["assignment_id"].is_string());

    let (waiting, launch) = team
        .resume_with_unknown_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_eq!(launch.session, first.session);
    assert!(
        launch
            .args
            .last()
            .unwrap()
            .contains(&crate::agents::open_wait::read_mail(1)),
        "the confirmed resume must bring the held letter: {:?}",
        launch.args
    );
    assert!(
        waiting["unread_dispatch_after_reset"].is_null(),
        "{waiting}"
    );
    assert_one_letter(&core, &waiting);
    let (mut receiver, _) = core.capability(&launch).await;
    let inbox = receiver.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{inbox}");
    ok(&receiver
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await);
    assert_no_letter(&core, &waiting);

    let hand_in = json!({
        "task_id":first_task, "result":"ready", "summary":"First assignment complete",
        "report":"The first dispatch was read and its assignment is complete.",
    });
    ok(&receiver
        .mutation("task.return", hand_in, Uuid::now_v7())
        .await);

    prove_codex(&core, &waiting["terminal"], &launch, true).await;
    codex_reaches_limit(&core, &account, &waiting, &launch).await;
    let later = team.assignment(&waiting, "Deliver the next letter").await;
    assert!(ok(&dispatch(&mut team.owner, later).await)["assignment_id"].is_string());
    assert_one_letter(&core, &waiting);
    assert!(
        launches.try_recv().is_err(),
        "the old yes started the next letter"
    );

    fs::remove_file(account.home.join(TELLS_NO_LIMITS)).unwrap();
    let at = now().max(since);
    wait("the new quota question follows the stop", || {
        (now() > at).then_some(())
    })
    .await;
    let room = core
        .service()
        .read_account_limits(&account.id)
        .unwrap()
        .reading
        .unwrap();
    assert_eq!(room.verdict, crate::wire::accounts::LimitVerdict::Room);
    assert!(
        shared
            .lock()
            .unwrap()
            .limits_asked_at(&account.id)
            .unwrap()
            .unwrap()
            > since
    );
    let (_, launch) = team.resume(&waiting, &launches).await;
    assert_eq!(launch.session, first.session);
    assert!(first_message(&launch).unwrap().contains("ade mail inbox"));
}

async fn claude_stops_without_a_date(core: &Core, team: &mut Team) -> (Account, Value, Client) {
    let (account, worker, launch, mut peer) = claude_ready_to_stop(core, team).await;
    claude_stops(core, &mut peer, &worker["terminal"], &launch).await;
    (account, worker, peer)
}

async fn claude_ready_to_stop(core: &Core, team: &mut Team) -> (Account, Value, Launch, Client) {
    let account = Account::register(
        core,
        &mut team.owner,
        "claude-stopped",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    let (worker, launch) = core
        .launch(
            &mut team.owner,
            &team.project,
            &account.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = &worker["terminal"];
    let peer = verified_claude(core, terminal, &launch, false).await;
    (account, worker, launch, peer)
}

async fn claude_stops(core: &Core, peer: &mut Client, terminal: &Value, launch: &Launch) {
    hook(
        peer,
        terminal,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit", "session_id":launch.session, "prompt":"Work"}),
    )
    .await;
    hook(
        peer,
        terminal,
        "StopFailure",
        json!({"hook_event_name":"StopFailure", "session_id":launch.session, "error":"rate_limit"}),
    )
    .await;
    wait("Claude stops without a date", || {
        let stored = adapter(core, terminal)?;
        (stored["binding"]["state"] == "at_limit"
            && stored["binding"]["limit"]["resets_at"].is_null())
        .then_some(())
    })
    .await;
}

async fn set_claude_key_account(team: &mut Team, account: &Account) {
    ok(&team
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"kind":"api_key","overage":"unknown"}),
        )
        .await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_without_a_quota_reader_offers_a_personal_resume_with_mail() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        eprintln!("Claude's quota probe is already unavailable on Windows");
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for (state, method) in [("signed_in", Some("oauth_token")), ("unknown", None)] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let mut team = Team::start(&core).await;
        let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
        fs::remove_file(account.home.join("remote-settings.json")).unwrap();
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let terminal = worker["terminal"]["id"].as_str().unwrap();
        let generation = worker["terminal"]["generation"].as_u64().unwrap();
        let (since, asked_before) = {
            let mut store = shared.lock().unwrap();
            let mut row = store.account(&account.id).unwrap().unwrap();
            row.account.sign_in.state = serde_json::from_value(json!(state)).unwrap();
            row.account.sign_in.method = method.map(str::to_owned);
            row.limit_failure = None;
            store
                .apply(&[crate::store::Change::PutAccount(&row)])
                .unwrap();
            let (_, limit) = store.undated_limit(terminal, generation).unwrap().unwrap();
            (limit.since, store.limits_asked_at(&account.id).unwrap())
        };
        let assignment = team
            .assignment(&worker, "Wait for a person to resume")
            .await;
        ok(&dispatch(&mut team.owner, assignment).await);
        assert_one_letter(&core, &worker);
        fs::write(
            service.platform.paths.dirs().state.join("ui-settings.json"),
            r#"{"language":"ru"}"#,
        )
        .unwrap();
        service.notifications.test_capture(&service);
        service
            .pty
            .test_look_at_undated_limits(&service, since + 30 * 60_000);
        assert_eq!(
            service.notifications.test_shown(),
            [
                "Лимит Claude Code исчерпан, время сброса неизвестно. Письма ждут. Продолжите сами, во вкладке агента."
            ],
            "sign-in {state}, {method:?}"
        );
        assert_eq!(
            shared
                .lock()
                .unwrap()
                .undated_limit_due(&account.id)
                .unwrap(),
            None
        );
        let tabs = team.owner.req("terminal.list", json!({})).await;
        let tab = ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal)
            .unwrap();
        assert!(
            tab["waits"]["id"]
                .as_str()
                .unwrap()
                .starts_with("limit_undated:manual:")
        );
        let (launched, resume) = team.resume(&worker, &core.launches).await;
        assert!(first_message(&resume).unwrap().contains("ade mail inbox"));
        assert!(launched["unread_dispatch_after_reset"].is_null());
        assert_eq!(
            shared.lock().unwrap().limits_asked_at(&account.id).unwrap(),
            asked_before
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_resume_does_not_promise_automatic_mail_without_a_quota_reader() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::start(&core).await;
    let (_account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
    // Automatic recovery is allowed, but the account's managed settings prevent a quota probe.
    ok(&team
        .owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":worker["role"]["id"], "on_reboot":true, "on_crash":false, "on_reset":true,
                "authority":"ade", "expect_revision":0,
            }),
        )
        .await);
    let assignment = team.assignment(&worker, "Wait for a readable reset").await;
    ok(&dispatch(&mut team.owner, assignment).await);
    // The PM can relaunch an owner-started worker in this project.
    let (mut pm, _) = core.capability(&team.pm_launch).await;
    let mut args = stop(&worker);
    args["session"] = json!("resume");
    let resumed = pm.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let waiting = ok(&resumed);
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    assert!(!first_message(&launch).is_some_and(|text| text.contains("ade mail inbox")));
    assert_eq!(
        waiting["unread_dispatch_after_reset"],
        json!({"by_itself":false}),
        "a resume without a quota reader must not promise automatic dispatch"
    );
    assert_one_letter(&core, &worker);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_undated_stop_on_a_key_account_resumes_with_its_letter() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
    set_claude_key_account(&mut team, &account).await;
    let args = team.assignment(&worker, "Work on the key account").await;
    ok(&dispatch(&mut team.owner, args).await);
    let (launched, resume) = team.resume(&worker, &core.launches).await;
    assert!(
        first_message(&resume).unwrap().contains("ade mail inbox"),
        "the key account receives the letter with its first prompt"
    );
    assert!(launched["unread_dispatch_after_reset"].is_null());
    assert!(adapter(&core, &launched["terminal"]).unwrap()["carried_limit"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_undated_stop_on_a_key_account_does_not_begin_a_quota_recovery() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 50\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::start(&core).await;
    let (account, worker, peer) = claude_stops_without_a_date(&core, &mut team).await;
    let project = team.project.clone();
    ok(&team
        .owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":worker["role"]["id"], "on_reboot":true, "on_crash":false, "on_reset":true,
                "authority":"ade", "expect_revision":0,
            }),
        )
        .await);
    set_claude_key_account(&mut team, &account).await;
    let terminal = &worker["terminal"];
    let service = core.service();
    let shared = service.store_handle().unwrap();
    assert!(
        shared
            .lock()
            .unwrap()
            .undated_limit(
                terminal["id"].as_str().unwrap(),
                terminal["generation"].as_u64().unwrap(),
            )
            .unwrap()
            .is_none(),
        "a key account has no undated recovery wait"
    );
    drop(shared);
    drop(service);
    drop(peer);
    drop(team);
    core.restart();
    let mut owner = core.owner().await;
    let result = wait_recovery(&mut owner, &project, &worker, "failed").await;
    assert_eq!(result["reason"], "billing_route", "{result}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_resumes_readerless_claude_with_its_queued_letter() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (_, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
    let args = team.assignment(&worker, "Work after a manual resume").await;
    ok(&dispatch(&mut team.owner, args).await);
    let (launched, resume) = team.resume(&worker, &core.launches).await;
    assert!(
        first_message(&resume).unwrap().contains("ade mail inbox"),
        "a person's start releases the letter when the account cannot be asked"
    );
    assert!(launched["unread_dispatch_after_reset"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_codex_resume_asks_for_room_at_the_press() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let questions = Arc::new(AtomicUsize::new(0));
    let asked = questions.clone();
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method == "account/rateLimits/read" {
            asked.fetch_add(1, Ordering::SeqCst);
        }
    });
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    let before_stop = now();
    account.reading_at(&core, 20, before_stop + 60 * 60_000, before_stop);
    wait("the cached quota question predates the stop", || {
        (now() > before_stop).then_some(())
    })
    .await;
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let stopped = adapter(&core, &worker["terminal"]).unwrap();
    let since = parse_limit_timestamp(stopped["binding"]["state_since"].as_str().unwrap()).unwrap();
    let shared = core.service().store_handle().unwrap();
    assert_eq!(
        shared.lock().unwrap().limits_asked_at(&account.id).unwrap(),
        Some(before_stop)
    );
    assert!(before_stop < since && now() - before_stop < 30_000);
    let args = team
        .assignment(&worker, "Start after the question at the press")
        .await;
    ok(&dispatch(&mut team.owner, args).await);
    let before = questions.load(Ordering::SeqCst);
    let (launched, resume) = team.resume(&worker, &launches).await;
    assert!(
        first_message(&resume).unwrap().contains("ade mail inbox"),
        "the answer asked at the press releases the queued letter"
    );
    assert!(launched["unread_dispatch_after_reset"].is_null());
    assert_eq!(questions.load(Ordering::SeqCst), before + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_codex_resume_starts_without_mail_if_the_reply_is_full() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let questions = Arc::new(AtomicUsize::new(0));
    let used = Arc::new(AtomicUsize::new(20));
    let asked = questions.clone();
    let answer = used.clone();
    let launches = fake_codex_with_limit(
        &core,
        move |_, method| {
            if method == "account/rateLimits/read" {
                asked.fetch_add(1, Ordering::SeqCst);
            }
        },
        |_, _| {},
        move || answer.load(Ordering::SeqCst),
    );
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_reaches_limit(&core, &account, &worker, &first).await;
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    used.store(100, Ordering::SeqCst);
    let args = team.assignment(&worker, "Hold after the full answer").await;
    ok(&dispatch(&mut team.owner, args).await);
    let before = questions.load(Ordering::SeqCst);
    let (waiting, launched) = team
        .resume_with_full_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_eq!(
        launched.args.last(),
        Some(&first.session),
        "a full answer keeps the letter queued"
    );
    let dispatch = &waiting["unread_dispatch_after_reset"];
    assert!(
        dispatch["at"].is_string(),
        "the full answer keeps its reset date: {dispatch}"
    );
    assert_eq!(
        waiting["terminal"]["agent"]["limit"]["resets_at"],
        dispatch["at"]
    );
    assert!(
        waiting["terminal"]["waits"]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("limit_dispatch:")),
        "the dated tab still says its letter waits"
    );
    let watched = codex_wait(
        &mut team.owner,
        &waiting["terminal"],
        json!(["needs_owner"]),
    )
    .await;
    assert_eq!(watched["met"][0]["condition"], "needs_owner");
    assert_eq!(watched["tabs"][0]["limit"]["resets_at"], dispatch["at"]);
    assert_one_letter(&core, &waiting);
    assert_eq!(questions.load(Ordering::SeqCst), before + 1);
    let (waiting_again, launched_again) = team
        .resume_with_full_limit_confirmation(&waiting, &account, &launches)
        .await;
    assert_eq!(launched_again.args.last(), Some(&first.session));
    assert_eq!(
        waiting_again["unread_dispatch_after_reset"]["at"],
        dispatch["at"]
    );
    assert!(
        waiting_again["terminal"]["waits"]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("limit_dispatch:")),
        "a second press keeps the date and the notice that the letter waits"
    );
    assert_eq!(questions.load(Ordering::SeqCst), before + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_codex_resume_keeps_mail_held_on_a_stale_reached_reply() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let questions = Arc::new(AtomicUsize::new(0));
    let stale = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = questions.clone();
    let answer = stale.clone();
    let launches = fake_codex_with_limit_reply(
        &core,
        "0.177.0",
        move |_, method| {
            if method == "account/rateLimits/read" {
                asked.fetch_add(1, Ordering::SeqCst);
            }
        },
        |_, _| {},
        move || {
            let mut bucket = json!({"limitId":"codex","primary":{
                "usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600,
            }});
            if answer.load(Ordering::SeqCst) {
                bucket["rateLimitReachedType"] = json!("primary");
                bucket["primary"]["usedPercent"] = json!(100);
                bucket["primary"]["resetsAt"] = json!(now() / 1000 - 60);
            }
            json!({"rateLimits":bucket})
        },
    );
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_reaches_limit(&core, &account, &worker, &first).await;
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    stale.store(true, Ordering::SeqCst);
    let assignment = team
        .assignment(&worker, "Hold despite the stale reset")
        .await;
    ok(&dispatch(&mut team.owner, assignment).await);
    let before = questions.load(Ordering::SeqCst);
    let (waiting, launched) = team
        .resume_with_unknown_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_eq!(questions.load(Ordering::SeqCst), before + 1);
    assert_eq!(launched.session, first.session);
    assert!(
        launched
            .args
            .last()
            .unwrap()
            .contains(&crate::agents::open_wait::read_mail(1)),
        "the reached reply with a past reset still needs a yes before mail can go in: {:?}",
        launched.args
    );
    assert!(
        waiting["unread_dispatch_after_reset"].is_null(),
        "{waiting}"
    );
    assert_one_letter(&core, &waiting);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_does_not_hold_mail_after_a_later_successful_turn() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let (waiting, resume) = team
        .resume_with_unknown_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_eq!(resume.args.last(), Some(&first.session));
    assert_eq!(
        adapter(&core, &waiting["terminal"]).unwrap()["binding"]["state"],
        "at_limit"
    );
    prove_codex(&core, &waiting["terminal"], &resume, true).await;
    let proved_at = now();
    wait("the next turn follows the binding", || {
        (now() > proved_at).then_some(())
    })
    .await;
    codex_turn(&core, &account, &waiting, &resume, "task_started").await;
    let rollout = account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        resume.session
    ));
    let mut file = fs::OpenOptions::new().append(true).open(rollout).unwrap();
    let aborted = json!({"type":"event_msg","timestamp":timestamp(now()),
        "payload":{"type":"turn_aborted","turn_id":"fixture-turn"}});
    writeln!(file, "{aborted}").unwrap();
    drop(file);
    wait("the interrupted turn leaves the old stop standing", || {
        (adapter(&core, &waiting["terminal"])?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    assert!(adapter(&core, &waiting["terminal"]).unwrap()["carried_limit"].is_object());
    codex_turn(&core, &account, &waiting, &resume, "task_started").await;
    codex_turn(&core, &account, &waiting, &resume, "task_complete").await;
    assert!(adapter(&core, &waiting["terminal"]).unwrap()["carried_limit"].is_null());

    let args = team
        .assignment(&waiting, "Deliver after the successful turn")
        .await;
    assert!(ok(&dispatch(&mut team.owner, args).await)["assignment_id"].is_string());
    let (resumed, launch) = team.resume(&waiting, &launches).await;
    assert!(first_message(&launch).unwrap().contains("ade mail inbox"));
    assert!(resumed["unread_dispatch_after_reset"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_move_is_shown_and_notified_before_and_after_undated_handoff() {
    use crate::wire::accounts::AccountMoveBlocked;

    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut team = Team::start(&core).await;
    let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
    let service = core.service();
    service.notifications.test_capture(&service);
    let shared = service.store_handle().unwrap();
    let terminal = worker["terminal"]["id"].as_str().unwrap();
    let generation = worker["terminal"]["generation"].as_u64().unwrap();
    let role = worker["role"]["id"].as_str().unwrap();
    let at = now();
    let block: AccountMoveBlocked = serde_json::from_value(json!({
        "block_id": Uuid::now_v7(),
        "terminal_id": terminal,
        "role_id": role,
        "client": "claude_code",
        "from_account_id": account.id,
        "evidence": {"signal": "claude_stop_failure_rate_limit", "detail": "At its limit", "reading": null},
        "skipped": [],
        "created_at": timestamp(at),
    }))
    .unwrap();
    let since = {
        let store = shared.lock().unwrap();
        let (_, limit) = store.undated_limit(terminal, generation).unwrap().unwrap();
        assert!(!store.undated_limit_handed_off(&account.id).unwrap());
        store.record_move_block(&block, role, at).unwrap();
        limit.since
    };
    let first = team.owner.req("terminal.list", json!({})).await;
    let blocked = |result: &Value| {
        ok(result)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal)
            .unwrap()["waits"]
            .clone()
    };
    let waits = blocked(&first);
    assert_eq!(
        waits["reason"], "move_blocked",
        "the blocked move must be shown immediately"
    );
    assert_eq!(waits["id"], block.block_id);
    let notified = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.stage == Stage::Core("notifications.owner_move_blocked"))
            .count()
    };
    wait("the move refusal notice", || {
        (notified() == 1).then_some(())
    })
    .await;

    service
        .pty
        .test_look_at_undated_limits(&service, since + 30 * 60_000);
    assert!(
        shared
            .lock()
            .unwrap()
            .undated_limit_handed_off(&account.id)
            .unwrap()
    );
    let later = team.owner.req("terminal.list", json!({})).await;
    assert_eq!(
        blocked(&later),
        waits,
        "the blocked move must stay first after the handoff"
    );
    assert_eq!(notified(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unconfirmed_resume_stays_visible_while_an_undated_limit_holds() {
    use crate::{
        agents::waits::{Asked, Tab, read},
        wire::{
            agents::{AdapterState, AdapterVerification},
            terminals::{State, WaitReason},
        },
    };

    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let args = team
        .assignment(&worker, "Leave work for the unconfirmed start")
        .await;
    ok(&dispatch(&mut team.owner, args).await);
    let (resumed, _) = team
        .resume_with_unknown_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_one_letter(&core, &resumed);
    let terminal = resumed["terminal"]["id"].as_str().unwrap();
    let generation = resumed["terminal"]["generation"].as_u64().unwrap();
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let state = store
        .claude_generation(terminal, generation)
        .unwrap()
        .unwrap();
    let binding = &state.binding;
    assert_eq!(binding.state, AdapterState::Starting);
    assert_eq!(binding.session.verification, AdapterVerification::Pending);
    assert!(state.prompt_passed());
    // The mail prompt leaves the new generation starting. The old stop still gates a press.
    let limit = store
        .limit_before_press(
            terminal,
            generation + 1,
            &binding.session,
            Some(&account.id),
        )
        .unwrap()
        .filter(|limit| limit.resets_at.is_none())
        .expect("the earlier undated stop still holds");
    let at = now();
    let assert_wait = |time| {
        let shown = read(
            &store,
            &Tab {
                id: terminal,
                project: Some(&team.project),
                state: State::Running,
                generation,
                binding,
                prompted: state.prompt_passed(),
                asked: Asked {
                    silent: Some(time - at),
                    ..Asked::default()
                },
            },
            time,
        )
        .unwrap();
        assert_eq!(
            shown.map(|wait| wait.reason),
            Some(WaitReason::StartUnconfirmed),
            "the unconfirmed start must stay visible while letters wait"
        );
    };
    assert_wait(at + 5 * 60_000);
    let handoff = limit.since + 30 * 60_000;
    store
        .claim_undated_limit_read(&account.id, handoff, Some(handoff + 30 * 60_000))
        .unwrap();
    assert_wait(handoff);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_codex_account_is_asked_once_per_half_hour_across_a_restart() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    fs::write(
        service.platform.paths.dirs().state.join("ui-settings.json"),
        r#"{"language":"en"}"#,
    )
    .unwrap();
    service.notifications.test_capture(&service);
    let questions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = questions.clone();
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method == "account/rateLimits/read" {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    let mut team = Team::start(&core).await;
    let (account, first, first_launch) = team.codex(&core, &launches).await;
    let second = start_codex(&mut team.owner, &team.project, &account, "second").await;
    let second_launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &second_launch);
    prove_codex(&core, &second["terminal"], &second_launch, false).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    for (role, launch) in [(&first, &first_launch), (&second, &second_launch)] {
        codex_reaches_limit(&core, &account, role, launch).await;
        let args = team.assignment(role, "Keep this letter unread").await;
        assert!(ok(&dispatch(&mut team.owner, args).await)["assignment_id"].is_string());
        assert_one_letter(&core, role);
    }
    // Both agents stand at their limits until the core restarts. A person's Stop ends the wait.
    let limits = || {
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        store.undated_limit_waits().unwrap()
    };
    let waits = limits();
    assert_eq!(waits.len(), 2);
    assert!(waits.iter().all(|wait| wait.account == account.id));
    let half_hour = 30 * 60_000;
    let first_due = waits[0].since + half_hour;
    let before = questions.load(Ordering::SeqCst);
    service
        .pty
        .test_look_at_undated_limits(&service, first_due - 1);
    assert_eq!(questions.load(Ordering::SeqCst), before);
    service.pty.test_look_at_undated_limits(&service, first_due);
    assert_eq!(questions.load(Ordering::SeqCst), before + 1);
    assert_eq!(
        service.notifications.test_shown(),
        [
            "The Codex limit is used up and its reset time is unknown. Letters are waiting, and adehq keeps checking. You can also go on earlier, in the agent's tab."
        ],
    );
    assert!(launches.try_recv().is_err());
    drop(service);
    drop(team);

    core.restart();
    let _ready = core.owner().await;
    let service = core.service();
    service.notifications.test_capture(&service);
    let shared = service.store_handle().unwrap();
    let due = shared
        .lock()
        .unwrap()
        .undated_limit_due(&account.id)
        .unwrap();
    assert_eq!(
        due,
        Some(first_due + half_hour),
        "the next half-hour claim survives the restart"
    );
    service
        .pty
        .test_look_at_undated_limits(&service, first_due + half_hour - 1);
    assert_eq!(questions.load(Ordering::SeqCst), before + 1);
    fs::remove_file(account.home.join(TELLS_NO_LIMITS)).unwrap();
    service
        .pty
        .test_look_at_undated_limits(&service, first_due + half_hour);
    assert_eq!(questions.load(Ordering::SeqCst), before + 2);
    assert!(service.notifications.test_shown().is_empty());
    assert!(
        shared
            .lock()
            .unwrap()
            .undated_limit_waits()
            .unwrap()
            .is_empty()
    );
    service
        .pty
        .test_look_at_undated_limits(&service, first_due + 2 * half_hour);
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .undated_limit_due(&account.id)
            .unwrap(),
        None
    );
    assert_eq!(questions.load(Ordering::SeqCst), before + 2);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sending_a_terminal_line_at_an_undated_limit_asks_for_room() {
    for used in [20, 100] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let questions = Arc::new(AtomicUsize::new(0));
        let asked = questions.clone();
        let launches = fake_codex_with_limit(
            &core,
            move |_, method| {
                if method == "account/rateLimits/read" {
                    asked.fetch_add(1, Ordering::SeqCst);
                }
            },
            |_, _| {},
            move || used,
        );
        let mut team = Team::start(&core).await;
        let (account, worker, first) = team.codex(&core, &launches).await;
        let before_stop = now();
        account.reading_at(&core, 20, before_stop + 60 * 60_000, before_stop);
        wait("the cached question predates the stop", || {
            (now() > before_stop).then_some(())
        })
        .await;
        codex_reaches_limit(&core, &account, &worker, &first).await;
        let terminal = &worker["terminal"];
        let id = terminal["id"].as_str().unwrap();
        let generation = terminal["generation"].as_u64().unwrap();
        let shared = core.service().store_handle().unwrap();
        let since = shared
            .lock()
            .unwrap()
            .undated_limit(id, generation)
            .unwrap()
            .unwrap()
            .1
            .since;
        assert!(before_stop < since);
        let args = team
            .assignment(&worker, "A letter for the agent at its limit")
            .await;
        ok(&dispatch(&mut team.owner, args).await);
        assert_one_letter(&core, &worker);

        let attached = terminal_call(
            &mut team.owner,
            "terminal.attach",
            json!({"terminal_id": id, "mode": "control"}),
        )
        .await;
        let before = questions.load(Ordering::SeqCst);
        let input = |data| json!({"stream": attached["stream"], "expect_generation": generation, "data": data});
        terminal_call(&mut team.owner, "terminal.input", input("Q29udGludWU=")).await;
        assert_eq!(
            questions.load(Ordering::SeqCst),
            before,
            "a draft asks nothing"
        );
        terminal_call(&mut team.owner, "terminal.input", input("DQ==")).await;
        terminal_call(
            &mut team.owner,
            "terminal.detach",
            json!({"stream": attached["stream"]}),
        )
        .await;
        wait(
            "the Enter press asks and saves quota for the running Codex",
            || {
                let store = shared.lock().unwrap();
                let asked_at = store.limits_asked_at(&account.id).unwrap()?;
                (questions.load(Ordering::SeqCst) == before + 1 && asked_at > since).then_some(())
            },
        )
        .await;
        let (limit, room) = {
            let store = shared.lock().unwrap();
            let current = store.claude_generation(id, generation).unwrap().unwrap();
            store
                .limit_before_resume(
                    id,
                    generation + 1,
                    &current.binding.session,
                    Some(&account.id),
                )
                .unwrap()
        };
        assert_eq!(room, used == 20);
        assert_eq!(limit.is_none(), room);
        assert!(
            launches.try_recv().is_err(),
            "the quota question begins no turn"
        );
        if room {
            let (_, resumed) = team.resume(&worker, &launches).await;
            assert!(first_message(&resumed).unwrap().contains("ade mail inbox"));
            assert_eq!(
                questions.load(Ordering::SeqCst),
                before + 1,
                "the resume reuses the answer from the press"
            );
        } else {
            assert_one_letter(&core, &worker);
        }
    }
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

/// A queued brief on a resumed thread. The old thread id is known before
/// the new process has reported its binding or begun a turn.
struct CodexDispatch {
    team: Team,
    core: Core,
    account: Account,
    role: Value,
    launch: Launch,
    task: Value,
    notice: String,
}

impl CodexDispatch {
    async fn start() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut team = Team::start(&core).await;
        let account = Account::create_codex(&mut team.owner, "codex-lead").await;
        account.catalogue(&["gpt-6.2-sol"]);
        let started = team.owner.mutation("agent.start", json!({
            "project_id":team.project, "role":{"key":"codex-lead","title":"Codex lead"},
            "client":"codex", "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
            "cwd":{"kind":"project"}, "control":{"set":"lead"}, "prompt":"Fixture brief"
        }), Uuid::now_v7()).await;
        let lead = ok(&started);
        let first = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &first);
        prove_codex(&core, &lead["terminal"], &first, false).await;
        wait("a resumable thread", || {
            (adapter(&core, &lead["terminal"])?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        let mut args = stop(lead);
        args["stop_now"] = json!(true);
        let stopped = team
            .owner
            .mutation("agent.stop", args, Uuid::now_v7())
            .await;
        assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
        let created = team
            .owner
            .mutation(
                "task.create",
                json!({
                    "project_id":team.project, "title":"Check the report", "kind":"routine"
                }),
                Uuid::now_v7(),
            )
            .await;
        let task = ok(&created)["task"]["id"].clone();
        let sent = dispatch(
            &mut team.owner,
            json!({
                "task_id":task, "purpose":"lead", "note":BRIEF,
                "to":{"kind":"role","role_id":lead["role"]["id"]}
            }),
        )
        .await;
        assert_eq!(ok(&sent)["queued_dispatch"]["purpose"], "lead");
        let queued = &ok(&sent)["queued_dispatch"];
        assert_eq!(queued["reason"], "stopped_by_person");
        let stopped: bool = core
            .db()
            .query_row(
                "SELECT idle_input IS NULL FROM task_dispatch_queue WHERE op_id = ?1",
                [queued["op_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stopped);
        let resumed = team
            .owner
            .mutation(
                "agent.relaunch",
                json!({
                    "role_id":lead["role"]["id"], "expect_generation":1, "session":"resume",
                    "account_id":account.id, "expect_account_id":account.id
                }),
                Uuid::now_v7(),
            )
            .await;
        let role = ok(&resumed).clone();
        assert_eq!(role["terminal"]["generation"], 2);
        let launch = launched(&launches, &first.session, "the lead resumes with the brief");
        wait("the queued launch", || {
            terminal_generation(&core, &role["terminal"], 2)
        })
        .await;
        let detail = task_detail(&mut team.owner, &task).await;
        let entry = &detail["queued_dispatches"][0];
        assert_eq!(entry["state"], "admitted");
        let notice = core
            .db()
            .query_row(
                "SELECT id FROM messages WHERE task_id = ?1 AND to_role_id = ?2
             AND json_extract(notice, '$.event') = 'dispatched'
             AND json_extract(notice, '$.assignment_id') = ?3",
                params![
                    task.as_str(),
                    role["role"]["id"].as_str(),
                    entry["assignment_id"].as_str()
                ],
                |row| row.get(0),
            )
            .unwrap();
        let queued = Self {
            team,
            core,
            account,
            role,
            launch,
            task,
            notice,
        };
        queued.reserved();
        queued
    }

    fn reserved(&self) {
        use crate::wire::tasks::TaskMailDeliveryState;
        let shared = self.core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let letter = store.mail(&self.notice).unwrap().unwrap();
        assert_eq!(letter.delivery.state, TaskMailDeliveryState::Delivered);
        assert_eq!(letter.delivery.deliveries, 0);
        assert!(store.mail_delivery(&self.notice).unwrap().is_none());
        let held: bool = self.core.db().query_row(
            "SELECT delivered_terminal_id = ?2 AND delivered_generation = ?3 AND to_role_id = ?4
             FROM messages WHERE id = ?1",
            params![
                self.notice,
                self.role["terminal"]["id"].as_str(),
                self.role["terminal"]["generation"].as_i64(),
                self.role["role"]["id"].as_str()
            ],
            |row| row.get(0),
        ).unwrap();
        assert!(held, "the original launch still owns the notice");
        assert!(
            store
                .role_queued_mail(self.role["role"]["id"].as_str().unwrap())
                .unwrap()
                .iter()
                .all(|row| row.id != self.notice)
        );
    }

    async fn bind(&self) {
        prove_codex(&self.core, &self.role["terminal"], &self.launch, true).await;
    }

    async fn prove_turn(&self) {
        use crate::wire::tasks::TaskMailDeliveryState;
        self.bind().await;
        self.reserved();
        let bound = now();
        wait("a later rollout timestamp", || {
            (now() > bound).then_some(())
        })
        .await;
        codex_turn(
            &self.core,
            &self.account,
            &self.role,
            &self.launch,
            "task_started",
        )
        .await;
        let shared = self.core.service().store_handle().unwrap();
        wait("the rollout takes the brief", || {
            let row = shared.lock().unwrap().mail(&self.notice).unwrap().unwrap();
            (row.delivery.state == TaskMailDeliveryState::Acked).then_some(())
        })
        .await;
        self.acked_once();
    }

    fn acked_once(&self) {
        use crate::wire::tasks::{TaskMailDeliveryState, TaskMailbox};
        let shared = self.core.service().store_handle().unwrap();
        let letter = shared.lock().unwrap().mail(&self.notice).unwrap().unwrap();
        assert_eq!(letter.delivery.state, TaskMailDeliveryState::Acked);
        assert_eq!(letter.delivery.deliveries, 1);
        assert_eq!(
            letter.to,
            TaskMailbox::Role {
                role_id: self.role["role"]["id"].as_str().unwrap().to_owned()
            }
        );
    }

    async fn complete(&mut self) {
        let result = codex_notify(
            &mut self.team.owner,
            &self.role["terminal"],
            &self.launch.session,
        )
        .await;
        assert_eq!(result["met"][0]["condition"], "turn_ended", "{result}");
    }

    async fn end(&mut self) {
        let result = self
            .team
            .owner
            .mutation("agent.stop", stop(&self.role), Uuid::now_v7())
            .await;
        assert_eq!(ok(&result)["terminal"]["state"], "exited");
    }

    async fn returns_unconfirmed(&mut self) {
        use crate::wire::tasks::TaskMailDeliveryState;
        self.complete().await;
        self.reserved();
        self.end().await;
        let shared = self.core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let letter = store.mail(&self.notice).unwrap().unwrap();
        assert_eq!(letter.delivery.state, TaskMailDeliveryState::Queued);
        assert_eq!(letter.delivery.deliveries, 0);
        let queued = store
            .role_queued_mail(self.role["role"]["id"].as_str().unwrap())
            .unwrap();
        assert_eq!(queued.iter().filter(|row| row.id == self.notice).count(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_completion_cannot_take_a_brief_with_a_pending_binding() {
    let mut queued = CodexDispatch::start().await;
    let binding = adapter(&queued.core, &queued.role["terminal"]).unwrap();
    assert_eq!(binding["binding"]["session"]["verification"], "pending");
    assert_eq!(binding["binding"]["session"]["id"], queued.launch.session);
    queued.returns_unconfirmed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_completion_without_a_turn_after_binding_cannot_take_the_brief() {
    let mut queued = CodexDispatch::start().await;
    queued.bind().await;
    queued.returns_unconfirmed().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_turn_begun_after_binding_takes_the_brief_once() {
    let mut queued = CodexDispatch::start().await;
    queued.prove_turn().await;
    queued.complete().await;
    queued.end().await;
    queued.acked_once();
}

impl CodexDispatch {
    async fn reassign(&mut self) -> Value {
        let result = self
            .team
            .owner
            .mutation(
                "task.reassign",
                json!({
                    "project_id":self.team.project, "task_ids":[self.task],
                    "from":{"kind":"role","role_id":self.role["role"]["id"]},
                    "to":{"kind":"role","role_id":self.team.lead["role"]["id"]}
                }),
                Uuid::now_v7(),
            )
            .await;
        assert_eq!(ok(&result)["tasks"][0]["id"], self.task);
        ok(&result)["messages"].clone()
    }

    fn new_holders_mail(&self) -> Vec<crate::wire::tasks::TaskMail> {
        let shared = self.core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        store
            .role_queued_mail(self.team.lead["role"]["id"].as_str().unwrap())
            .unwrap()
            .into_iter()
            .filter(|row| row.task_id.as_deref() == self.task.as_str())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reassign_counts_and_moves_only_the_ordinary_letter_beside_a_queued_brief() {
    for with_note in [false, true] {
        let mut queued = CodexDispatch::start().await;
        let note = if with_note {
            let sent = queued
                .team
                .owner
                .mutation(
                    "mail.send",
                    json!({
                        "project_id":queued.team.project, "task_id":queued.task,
                        "to":{"kind":"role","role_id":queued.role["role"]["id"]},
                        "text":"Also check the appendix."
                    }),
                    Uuid::now_v7(),
                )
                .await;
            assert_eq!(ok(&sent)["message"]["delivery"]["state"], "queued");
            Some(ok(&sent)["message"]["id"].as_str().unwrap().to_owned())
        } else {
            None
        };
        let count = queued.reassign().await;
        assert_eq!(count, u64::from(with_note));
        queued.reserved();
        let moved = queued.new_holders_mail();
        assert!(moved.iter().all(|row| row.id != queued.notice));
        if let Some(id) = note {
            assert_eq!(moved.iter().filter(|row| row.id == id).count(), 1);
            let shared = queued.core.service().store_handle().unwrap();
            let old = shared
                .lock()
                .unwrap()
                .role_queued_mail(queued.role["role"]["id"].as_str().unwrap())
                .unwrap();
            assert!(old.iter().all(|row| row.id != id));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proof_after_reassign_acks_only_the_original_launch_notice() {
    use crate::wire::tasks::TaskNoticeEvent;
    let mut queued = CodexDispatch::start().await;
    let count = queued.reassign().await;
    let mail = queued.new_holders_mail();
    assert_eq!(mail.len(), 1, "{mail:?}");
    assert_eq!(
        mail[0].notice.as_ref().unwrap().event,
        TaskNoticeEvent::Reassigned
    );
    queued.prove_turn().await;
    queued.end().await;
    queued.acked_once();
    assert_eq!(queued.new_holders_mail().len(), 1);
    assert_eq!(count, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unproved_launch_releases_the_brief_once_to_the_new_holder_after_reassign() {
    use crate::wire::tasks::TaskMailDeliveryState;
    let mut queued = CodexDispatch::start().await;
    let count = queued.reassign().await;
    let shared = queued.core.service().store_handle().unwrap();
    let before = shared
        .lock()
        .unwrap()
        .mail(&queued.notice)
        .unwrap()
        .unwrap();
    queued.end().await;
    let mail = queued.new_holders_mail();
    let copies: Vec<_> = mail.iter().filter(|row| row.id == queued.notice).collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].delivery.state, TaskMailDeliveryState::Queued);
    assert_eq!(copies[0].delivery.deliveries, 0);
    let old = shared
        .lock()
        .unwrap()
        .role_queued_mail(queued.role["role"]["id"].as_str().unwrap())
        .unwrap();
    assert!(old.iter().all(|row| row.id != queued.notice));
    assert_eq!(before.delivery.state, TaskMailDeliveryState::Delivered);
    assert_eq!(count, 0);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_queued_dispatch_does_not_resume_after_codex_credits_turn_on() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "reading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (idle, _) = team.resume(&first, &launches).await;
    let args = team
        .assignment(&idle, "Queued while the subscription pays")
        .await;
    let task = args["task_id"].clone();
    let before = task_detail(&mut team.owner, &task).await;
    let answer = |has_credits| {
        json!({"rateLimits":{
            "limitId":"codex",
            "credits":{"hasCredits":has_credits,"balance":if has_credits {"10"} else {"0"},"unlimited":false},
            "primary":{"usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600}
        }})
    };
    let file = account.home.join(CODEX_LIMIT_ANSWER);
    let read = json!({"account_id":account.id});
    fs::write(&file, answer(false).to_string()).unwrap();
    ok(&team.owner.req("account.read_limits", read.clone()).await);
    let store = core.service().store_handle().unwrap();
    let account_id = account.id.clone();
    let credit_store = store.clone();
    let metered = move || {
        credit_store
            .lock()
            .unwrap()
            .account(&account.id)
            .unwrap()
            .unwrap()
            .account
            .is_metered()
    };
    assert!(!metered(), "the saved reading allows the initial dispatch");

    // Change the credits after the idle check has passed and the old process has stopped.
    let terminal = idle["terminal"]["id"].as_str().unwrap().to_owned();
    let generation = idle["terminal"]["generation"].as_u64().unwrap();
    let before_launch = core.service().pty.park_restart_of(&terminal);
    let parked = before_launch.clone();
    let parked_store = store.clone();
    let parked_terminal = terminal.clone();
    let mut owner = team.owner;
    let changed = tokio::spawn(async move {
        let queued = dispatch(&mut owner, args).await;
        let dispatch_id = ok(&queued)["queued_dispatch"]["op_id"]
            .as_str()
            .expect("the person's dispatch is queued")
            .to_owned();
        assert!(parked.parks_within(BOUND), "waiting for the queued spawn");
        let old = parked_store
            .lock()
            .unwrap()
            .generation(&parked_terminal, generation)
            .unwrap()
            .unwrap();
        assert_eq!(old.state, crate::store::GenerationState::Ended);
        assert_eq!(old.survivors, crate::wire::terminals::Survivors::None);
        fs::write(&file, answer(true).to_string()).unwrap();
        ok(&owner.req("account.read_limits", read).await);
        assert!(metered(), "the new credit reading must hold the start");
        (owner, dispatch_id)
    })
    .await;
    before_launch.open();
    let (mut owner, dispatch_id) = changed.unwrap();

    let detail = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut owner, &task).await;
            let entry = &detail["queued_dispatches"][0];
            assert_eq!(entry["op_id"], dispatch_id);
            if entry["state"] != "queued" {
                return detail;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the queued start must report its refusal");
    let refused = &detail["queued_dispatches"][0];
    assert_eq!(refused["state"], "refused", "{refused}");
    assert_eq!(refused["error"]["code"], "metered_target", "{refused}");
    assert_eq!(refused["error"]["details"]["account_id"], account_id);
    assert_eq!(
        refused["error"]["message"],
        "The target account may spend money"
    );
    assert_eq!(detail["id"], task);
    assert_eq!(detail["state"], "open");
    assert_eq!(detail["holder"], before["holder"]);
    let terminal = store.lock().unwrap().terminal(&terminal).unwrap().unwrap();
    assert_eq!(terminal.generation, generation);
    assert!(launches.recv_timeout(Duration::from_millis(100)).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_paid_claude_account_does_not_restart_for_the_owners_queued_task() {
    assert_owners_claude_queue_refused(100, "account_unusable").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extra_usage_enabled_after_queueing_keeps_the_idle_claude_agent_running() {
    assert_owners_claude_queue_refused(20, "metered_target").await;
}

async fn assert_owners_claude_queue_refused(percent: u8, code: &str) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let account = Account::register(
        &core,
        &mut team.owner,
        "worker-subscription",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let worker = super::choice::Working::start(
        &core,
        &mut team.owner,
        &team.project,
        Some(&account),
        &account,
    )
    .await;
    let args = team
        .assignment(&worker.started, "Work queued on a Claude subscription")
        .await;
    let task = args["task_id"].clone();
    let operations = core.service().pty.project_role_operations(&team.project);
    let (release, released) = mpsc::channel::<()>();
    let (held, holding) = mpsc::channel();
    let keeper = thread::spawn(move || {
        let _project = operations.lock().unwrap();
        held.send(()).unwrap();
        let _ = released.recv_timeout(BOUND);
    });
    holding.recv_timeout(BOUND).unwrap();
    let queued = dispatch(&mut team.owner, args).await;
    let dispatch_id = ok(&queued)["queued_dispatch"]["op_id"]
        .as_str()
        .expect("the owner's dispatch reached the idle queue");
    super::all_accounts::can_charge(&mut team.owner, &account).await;
    account.reading(&core, percent, now() + 3_600_000);
    release.send(()).unwrap();
    keeper.join().unwrap();

    let refused = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut team.owner, &task).await;
            let entry = &detail["queued_dispatches"][0];
            assert_eq!(entry["op_id"], dispatch_id, "{detail}");
            // At the limit the task stays in the queue, which says for what it waits.
            if entry["state"] != "queued" || percent == 100 && entry["error"].is_object() {
                return entry.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the queued dispatch settled");
    let state = if percent == 100 { "queued" } else { "refused" };
    assert_eq!(
        refused["state"], state,
        "the owner's queued dispatch must refuse: {refused}"
    );
    assert_eq!(refused["error"]["code"], code, "{refused}");
    if percent == 100 {
        assert_eq!(
            refused["error"]["details"]["reason"], "vendor_limit_reached",
            "{refused}"
        );
        assert!(refused["error"]["details"]["confirm_full_limit"].is_null());
    }
    worker.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_billing_approval_starts_a_leads_queued_codex_task() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, first, _) = team.codex(&core, &launches).await;
    let (idle, resumed) = team.resume(&first, &launches).await;
    super::all_accounts::can_charge(&mut team.owner, &account).await;
    let args = team
        .assignment(&idle, "Dispatch with billing approval")
        .await;
    let task = args["task_id"].clone();
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let queued = dispatch(&mut lead, args).await;
    let dispatch_id = ok(&queued)["queued_dispatch"]["op_id"].as_str().unwrap();
    let approval = tokio::time::timeout(BOUND, async {
        loop {
            let approvals = team
                .owner
                .req("control.approval.list", json!({"project_id":team.project}))
                .await;
            if let Some(card) = ok(&approvals)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|card| card["state"] == "pending" && card["op"] == "task.dispatch")
            {
                return card.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the dispatch asks the owner about the extra usage");
    assert_eq!(approval["subject"]["terms"]["account_id"], account.id);
    assert!(
        approval["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("overage_account"))
    );
    assert!(terminal_generation(&core, &idle["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
    let yes = json!({"approval_id":approval["id"], "decision":"approve"});
    ok(&team.owner.req("control.approval.decide", yes).await);

    let admitted = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut team.owner, &task).await;
            let entry = &detail["queued_dispatches"][0];
            if entry["state"] != "queued" {
                return entry.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the approved dispatch settled");
    assert_eq!(
        admitted["state"], "admitted",
        "an approved queued Codex dispatch must be admitted: {admitted}"
    );
    let launch = launched(
        &launches,
        &resumed.session,
        "an approved queued Codex dispatch must start",
    );
    assert_ne!(launch.pid, resumed.pid);
    let terminal = json!({"id":idle["terminal"]["id"],"generation":3});
    prove_codex(&core, &terminal, &launch, true).await;
    let detail = task_detail(&mut team.owner, &task).await;
    assert_eq!(detail["queued_dispatches"][0]["op_id"], dispatch_id);
    assert_eq!(
        detail["holder"]["holder"]["role_id"], idle["role"]["id"],
        "{detail}"
    );
}
