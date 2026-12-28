//! A dispatch already journaled when the payer's linked key runs out.
use super::*;
use crate::ipc::control::tests::account_plan::key_sign_in::{
    codex_check::{close_turn, mark_handoff},
    mark_linked,
};

struct HeldDispatch {
    worker: Value,
    launch: Launch,
    task: Value,
    queued: Value,
    wait: Value,
}

impl HeldDispatch {
    async fn at_balance(core: &Core, team: &mut Team, launches: &mpsc::Receiver<Launch>) -> Self {
        Self::queue_at_balance(core, team, launches, None).await
    }

    async fn queue_at_balance(
        core: &Core,
        team: &mut Team,
        launches: &mpsc::Receiver<Launch>,
        lead: Option<&mut Client>,
    ) -> Self {
        let (account, first, _) = team.codex(core, launches).await;
        let (worker, launch) = team.resume(&first, launches).await;
        let terminal = &worker["terminal"];
        let args = team
            .assignment(&worker, "Hold the queued work at the balance refusal")
            .await;
        let task = args["task_id"].clone();

        // The dispatch may journal the work, but its stop and resume must wait for the role fence.
        let (release, fence) = hold_attempt(core, &team.project).await;
        let response = dispatch(lead.unwrap_or(&mut team.owner), args).await;
        let queued = ok(&response)["queued_dispatch"]["op_id"].clone();
        assert!(
            queued.is_string(),
            "the original dispatch must be journaled: {response}"
        );

        // Journal the bare resume before its SessionStart report changes its readiness.
        prove_codex(core, terminal, &launch, true).await;
        record_balance_refusal(core, &account, terminal, &launch).await;
        release.send(()).unwrap();
        fence.await.unwrap();

        let wait = balance_wait(&mut team.owner, terminal).await;
        let detail = task_detail(&mut team.owner, &task).await;
        assert_eq!(detail["queued_dispatches"][0]["op_id"], queued);
        assert_eq!(detail["queued_dispatches"][0]["state"], "queued");
        assert_no_letter(core, &worker);
        Self {
            worker,
            launch,
            task,
            queued,
            wait,
        }
    }

    async fn continue_with(&self, owner: &mut Client) {
        continue_balance(owner, &self.worker["terminal"], &self.wait).await;
    }

    async fn settled(&self, owner: &mut Client) -> Value {
        tokio::time::timeout(BOUND, async {
            loop {
                let detail = task_detail(owner, &self.task).await;
                if detail["queued_dispatches"][0]["state"] != "queued" {
                    return detail;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the queued dispatch must settle")
    }
}

async fn record_balance_refusal(core: &Core, account: &Account, terminal: &Value, launch: &Launch) {
    mark_linked(core, account, terminal);
    mark_handoff(core, account, terminal);
    let rollout = account.home.join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    close_turn(
        core,
        terminal,
        &rollout,
        "task_complete",
        Value::Null,
        json!({"codex_error_info":"usage_limit_exceeded"}),
    )
    .await;
    wait("the queued agent records its balance refusal", || {
        adapter(core, terminal)?
            .get("key_balance_refusal")?
            .is_object()
            .then_some(())
    })
    .await;
}

async fn balance_wait(owner: &mut Client, terminal: &Value) -> Value {
    let id = terminal["id"].as_str().unwrap();
    let list = owner.req("terminal.list", json!({})).await;
    let tab = ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == id)
        .unwrap();
    assert_eq!(tab["generation"], terminal["generation"]);
    assert_eq!(tab["waits"]["reason"], "key_balance");
    tab["waits"]["id"].clone()
}

async fn continue_balance(owner: &mut Client, terminal: &Value, wait: &Value) {
    let result = owner
        .req(
            "agent.go_on",
            json!({"terminal_id":terminal["id"], "id":wait}),
        )
        .await;
    // The same wait ID acknowledges an already recorded decision without doing more.
    assert_eq!(ok(&result), &json!({}));
}

async fn hold_attempt(
    core: &Core,
    project: &str,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let operations = core.service().pty.project_role_operations(project);
    let (ready, held) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let fence = tokio::task::spawn_blocking(move || {
        let _guard = operations.lock().unwrap();
        ready.send(()).unwrap();
        let _ = released.blocking_recv();
    });
    held.await.unwrap();
    (release, fence)
}

async fn team_seeing_balance(core: &Core) -> Team {
    let mut team = Team::start(core).await;
    let features = [FEATURES, &["key_balance_wait"]].concat();
    team.owner = core.hello(core.owner_pid, None, &features).await.0;
    team
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuing_a_balance_wait_delivers_the_queued_dispatch_once_without_a_new_launch() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = team_seeing_balance(&core).await;
    let held = HeldDispatch::at_balance(&core, &mut team, &launches).await;
    held.continue_with(&mut team.owner).await;

    let detail = held.settled(&mut team.owner).await;
    let queue = &detail["queued_dispatches"][0];
    assert_eq!(queue["op_id"], held.queued);
    assert_eq!(
        queue["state"], "admitted",
        "Continue must deliver the queued dispatch: {queue}"
    );
    assert_eq!(
        detail["holder"]["holder"]["role_id"],
        held.worker["role"]["id"],
    );
    let (mut worker, _) = core.capability(&held.launch).await;
    let inbox = worker.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["task_id"], held.task);
    let ack = worker
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await;
    assert_eq!(ok(&ack)["messages"][0]["delivery"]["state"], "acked");
    held.continue_with(&mut team.owner).await;
    assert_eq!(
        ok(&worker.req("mail.inbox", json!({})).await)["messages"],
        json!([])
    );
    assert!(terminal_generation(&core, &held.worker["terminal"], 2).is_some());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dispatch_recalled_during_a_balance_wait_never_becomes_mail() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = team_seeing_balance(&core).await;
    let held = HeldDispatch::at_balance(&core, &mut team, &launches).await;
    let recalled = team
        .owner
        .mutation(
            "task.recall",
            json!({"queued_dispatch_id":held.queued, "why":"The work was withdrawn"}),
            Uuid::now_v7(),
        )
        .await;
    ok(&recalled);
    held.continue_with(&mut team.owner).await;
    let detail = task_detail(&mut team.owner, &held.task).await;
    assert_eq!(detail["queued_dispatches"][0]["state"], "withdrawn");
    assert_eq!(
        detail["holder"]["holder"]["role_id"],
        team.lead["role"]["id"]
    );
    assert_no_letter(&core, &held.worker);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_stopping_a_balance_wait_is_not_started_by_the_queued_dispatch() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = team_seeing_balance(&core).await;
    let held = HeldDispatch::at_balance(&core, &mut team, &launches).await;
    let mut args = stop(&held.worker);
    args["stop_now"] = json!(true);
    let stopped = team
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    let detail = held.settled(&mut team.owner).await;
    let queue = &detail["queued_dispatches"][0];
    assert_eq!(queue["op_id"], held.queued);
    assert_eq!(queue["state"], "refused", "{queue}");
    assert_eq!(queue["error"]["code"], "conflict", "{queue}");
    assert_eq!(
        queue["error"]["details"]["reason"], "stopped_by_person",
        "{queue}"
    );
    assert_eq!(
        detail["holder"]["holder"]["role_id"],
        team.lead["role"]["id"]
    );
    assert_no_letter(&core, &held.worker);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_that_exits_after_continue_does_not_get_the_queued_dispatch() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = team_seeing_balance(&core).await;
    let held = HeldDispatch::at_balance(&core, &mut team, &launches).await;
    let (release, fence) = hold_attempt(&core, &team.project).await;
    held.continue_with(&mut team.owner).await;
    let terminal = held.worker["terminal"]["id"].as_str().unwrap();
    crate::pty::tests_hook::tree(&core.service().pty, terminal)
        .signal(ade_platform::Signal::Terminate)
        .unwrap();
    wait("the original process exits without an agent.stop", || {
        let state: String = core
            .db()
            .query_row(
                "SELECT state FROM terminals WHERE id = ?1",
                [terminal],
                |row| row.get(0),
            )
            .ok()?;
        (state == "exited").then_some(())
    })
    .await;
    release.send(()).unwrap();
    fence.await.unwrap();
    let detail = held.settled(&mut team.owner).await;
    let queue = &detail["queued_dispatches"][0];
    assert_eq!(queue["op_id"], held.queued);
    assert_eq!(queue["state"], "refused", "{queue}");
    assert_eq!(queue["error"]["details"]["reason"], "changed", "{queue}");
    assert_eq!(
        detail["holder"]["holder"]["role_id"],
        team.lead["role"]["id"]
    );
    assert_no_letter(&core, &held.worker);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn balance_mail_needs_no_resume_binding_and_retires_the_pending_launch_card() {
    use crate::control::approvals::{Request, Terms};
    use crate::wire::control::{ControlApprovalReason, ControlApprovalSubject};

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let launches = fake_codex(&core);
    let mut team = team_seeing_balance(&core).await;
    let (mut lead, _) = core.capability(&team.lead_launch).await;
    let held = HeldDispatch::queue_at_balance(&core, &mut team, &launches, Some(&mut lead)).await;
    let terminal = &held.worker["terminal"];
    let role = held.worker["role"]["id"].as_str().unwrap();
    let card = {
        let service = core.service();
        let handle = service.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let entry = store
            .queued_dispatch(held.queued.as_str().unwrap())
            .unwrap()
            .unwrap();
        let receipt = crate::ipc::receipts::request(
            &entry.principal,
            service.status_data().core.instance_id,
            "task.dispatch",
            &Uuid::now_v7().to_string(),
            &crate::ipc::object(
                json!({"queue":entry.view.op_id,"revision":entry.approval_revision}),
            ),
        )
        .unwrap();
        let mut subject = ControlApprovalSubject::default();
        subject.terms.client = Some(AccountClient::Codex);
        let Err(error) = service.approvals.check(
            &service,
            &store,
            &Request::for_receipt(&receipt.request, None),
            Terms {
                project: team.project.clone(),
                subject,
                reasons: vec![ControlApprovalReason::ApiAccount],
            },
        ) else {
            panic!("the launch needs a decision")
        };
        assert_eq!(entry.view.target_role_id, role);
        let mut db = core.db();
        let write = db.transaction().unwrap();
        assert_eq!(write.execute(
            "UPDATE roles SET session = json_set(session, '$.verification', 'unverified') WHERE id = ?1",
            [role],
        ).unwrap(), 1);
        assert_eq!(
            write
                .execute(
                    "UPDATE generations SET launch = json_set(launch,
                    '$.adapter.binding.session.verification', 'unverified')
                 WHERE terminal_id = ?1 AND n = ?2",
                    params![terminal["id"].as_str(), terminal["generation"].as_i64()],
                )
                .unwrap(),
            1
        );
        write.commit().unwrap();
        error.details["approval_id"].clone()
    };
    held.continue_with(&mut team.owner).await;
    let detail = held.settled(&mut team.owner).await;
    let queue = &detail["queued_dispatches"][0];
    let verification: String = core
        .db()
        .query_row(
            "SELECT json_extract(session, '$.verification') FROM roles WHERE id = ?1",
            [role],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(verification, "unverified");
    assert_eq!(
        adapter(&core, terminal).unwrap()["binding"]["session"]["verification"],
        "unverified"
    );
    assert!(
        terminal_generation(&core, terminal, terminal["generation"].as_u64().unwrap()).is_some()
    );
    assert_eq!(queue["state"], "admitted", "mail needs no resume: {queue}");
    let list = team
        .owner
        .req("control.approval.list", json!({"project_id":team.project}))
        .await;
    let previous = ok(&list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == card)
        .unwrap();
    assert_eq!(previous["state"], "expired");
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_review_mail_reuses_the_same_maker_approval_but_asks_again_for_launch_terms() {
    use crate::control::approvals::{Request, Terms};
    use crate::wire::{
        common::ErrorCode,
        control::{ControlApprovalReason, ControlApprovalSubject},
        tasks::{TaskRef, TaskVendor},
    };

    const WHY: &str = "Only the author's vendor is available";
    for with_launch_terms in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex(&core);
        let mut team = team_seeing_balance(&core).await;
        let (account, author, author_launch) = team.codex(&core, &launches).await;
        codex_turn(&core, &account, &author, &author_launch, "task_started").await;

        let first = team
            .owner
            .mutation(
                "agent.start",
                json!({"project_id":team.project, "role":{"key":"reviewer","title":"Reviewer"},
                    "client":"codex","account_id":account.id,"model":"gpt-6.2-sol","effort":"high",
                    "cwd":{"kind":"project"},"control":{"set":"reviewer"},"prompt":"Review work"}),
                Uuid::now_v7(),
            )
            .await;
        let first = ok(&first).clone();
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &first["terminal"], &launch, false).await;
        wait("the reviewer's rollout is resumable", || {
            (adapter(&core, &first["terminal"])?["binding"]["session"]["resumable"] == true)
                .then_some(())
        })
        .await;
        let (reviewer, launch) = team.resume(&first, &launches).await;
        let terminal = &reviewer["terminal"];
        plan(&core, &team.project, &[(&account, None)], &[], false);
        let careful =
            json!({"step":"careful","by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
        core.db()
            .execute("UPDATE projects SET strictness = ?1", [careful.to_string()])
            .unwrap();

        let created = team
            .owner
            .mutation(
                "task.create",
                json!({"project_id":team.project,"kind":"research","title":"Review the report"}),
                Uuid::now_v7(),
            )
            .await;
        let task = ok(&created)["task"]["id"].clone();
        ok(&dispatch(
            &mut team.owner,
            json!({"task_id":task,"purpose":"lead","to":{"kind":"role","role_id":team.lead["role"]["id"]}}),
        )
        .await);
        let (mut lead, _) = core.capability(&team.lead_launch).await;
        let work = dispatch(
            &mut lead,
            json!({"task_id":task,"purpose":"work","note":"Write the report",
                "to":{"kind":"role","role_id":author["role"]["id"]}}),
        )
        .await;
        assert!(ok(&work)["assignment_id"].is_string(), "{work}");
        let (mut writer, _) = core.capability(&author_launch).await;
        ok(&writer
            .mutation(
                "task.return",
                json!({"task_id":task,"result":"ready","summary":"Ready","report":"Initial report"}),
                Uuid::now_v7(),
            )
            .await);

        let (release, fence) = hold_attempt(&core, &team.project).await;
        let queued = dispatch(
            &mut lead,
            json!({"task_id":task,"purpose":"review","note":"Review the report","same_maker":{"why":WHY},
                "to":{"kind":"role","role_id":reviewer["role"]["id"]}}),
        )
        .await;
        let queue_id = ok(&queued)["queued_dispatch"]["op_id"]
            .as_str()
            .expect("review dispatch must be journaled");
        // Record the previous decision under this queue's receipt. In the second arm its
        // launch terms are the only difference from the exception now needed for mail.
        let previous = {
            let service = core.service();
            let handle = service.store_handle().unwrap();
            let store = handle.lock().unwrap();
            let entry = store.queued_dispatch(queue_id).unwrap().unwrap();
            assert!(entry.idle_input.is_some(), "the queue must be for a resume");
            let task = store
                .task(&TaskRef::Id {
                    task_id: task.as_str().unwrap().into(),
                })
                .unwrap()
                .unwrap();
            let role = store.role(&entry.view.target_role_id).unwrap().unwrap();
            let mut subject = ControlApprovalSubject {
                role_key: Some(role.key.clone()),
                role_title: Some(role.shown_title().into()),
                same_maker: crate::strictness::same_maker(
                    &store,
                    &task,
                    &[TaskVendor::Openai],
                    WHY,
                )
                .unwrap(),
                ..Default::default()
            };
            assert!(subject.same_maker.is_some());
            if with_launch_terms {
                subject.terms.client = Some(AccountClient::Codex);
            }
            let receipt = crate::ipc::receipts::request(
                &entry.principal,
                service.status_data().core.instance_id,
                "task.dispatch",
                &Uuid::now_v7().to_string(),
                &crate::ipc::object(
                    json!({"queue":entry.view.op_id,"revision":entry.approval_revision}),
                ),
            )
            .unwrap();
            let Err(error) = service.approvals.check(
                &service,
                &store,
                &Request::for_receipt(&receipt.request, None),
                Terms {
                    project: team.project.clone(),
                    subject,
                    reasons: vec![ControlApprovalReason::Strictness],
                },
            ) else {
                panic!("the exception must ask the person");
            };
            assert_eq!(error.code, ErrorCode::ApprovalRequired);
            error.details["approval_id"].clone()
        };
        let decided = team
            .owner
            .req(
                "control.approval.decide",
                json!({"approval_id":previous,"decision":"approve"}),
            )
            .await;
        assert_eq!(ok(&decided)["approval"]["state"], "approved");

        prove_codex(&core, terminal, &launch, true).await;
        record_balance_refusal(&core, &account, terminal, &launch).await;
        let wait = balance_wait(&mut team.owner, terminal).await;
        continue_balance(&mut team.owner, terminal, &wait).await;
        release.send(()).unwrap();
        fence.await.unwrap();
        if with_launch_terms {
            let approval = tokio::time::timeout(BOUND, async {
                loop {
                    let detail = task_detail(&mut team.owner, &task).await;
                    let queue = &detail["queued_dispatches"][0];
                    assert_eq!(queue["state"], "queued", "{queue}");
                    let list = team
                        .owner
                        .req("control.approval.list", json!({"project_id":team.project}))
                        .await;
                    let approvals = ok(&list)["approvals"].as_array().unwrap();
                    if let Some(card) = approvals.iter().find(|card| card["state"] == "pending")
                        && queue["reason"] == "approval_pending"
                    {
                        assert_ne!(card["id"], previous);
                        assert_eq!(card["subject"]["same_maker"]["why"], WHY);
                        assert_eq!(card["subject"]["terms"], json!({}));
                        break card["id"].clone();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("different launch terms must ask for a fresh exception approval");
            assert_no_letter(&core, &reviewer);
            assert!(launches.try_recv().is_err());
            ok(&team
                .owner
                .req(
                    "control.approval.decide",
                    json!({"approval_id":approval,"decision":"approve"}),
                )
                .await);
        }

        let held = HeldDispatch {
            worker: reviewer,
            launch,
            task,
            queued: json!(queue_id),
            wait,
        };
        let detail = held.settled(&mut team.owner).await;
        assert_eq!(
            detail["queued_dispatches"][0]["state"], "admitted",
            "the matching exception must allow delivery: {}",
            detail["queued_dispatches"][0],
        );
        assert_eq!(detail["same_maker"][0]["why"], WHY);
        if !with_launch_terms {
            let list = team
                .owner
                .req("control.approval.list", json!({"project_id":team.project}))
                .await;
            let prior = ok(&list)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|card| card["id"] == previous)
                .expect("the same approval must be used");
            assert_eq!(prior["state"], "used");
        }
        let (mut reader, _) = core.capability(&held.launch).await;
        let reply = reader.req("mail.inbox", json!({})).await;
        let messages = ok(&reply)["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["task_id"], held.task);
        assert!(terminal_generation(&core, &held.worker["terminal"], 2).is_some());
        assert!(launches.try_recv().is_err());
    }
}
