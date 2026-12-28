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
        let (account, first, _) = team.codex(core, launches).await;
        let (worker, launch) = team.resume(&first, launches).await;
        let terminal = &worker["terminal"];
        let args = team
            .assignment(&worker, "Hold the queued work at the balance refusal")
            .await;
        let task = args["task_id"].clone();

        // The dispatch may journal the work, but its stop and resume must wait for the role fence.
        let operations = core.service().pty.project_role_operations(&team.project);
        let (ready, held) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let fence = tokio::task::spawn_blocking(move || {
            let _guard = operations.lock().unwrap();
            ready.send(()).unwrap();
            let _ = released.blocking_recv();
        });
        held.await.unwrap();
        let response = dispatch(&mut team.owner, args).await;
        let queued = ok(&response)["queued_dispatch"]["op_id"].clone();
        assert!(
            queued.is_string(),
            "the original dispatch must be journaled: {response}"
        );

        // Journal the bare resume before its SessionStart report changes its readiness.
        prove_codex(core, terminal, &launch, true).await;
        mark_linked(core, &account, terminal);
        mark_handoff(core, &account, terminal);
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
        let id = terminal["id"].as_str().unwrap();
        let generation = terminal["generation"].as_u64().unwrap();
        wait("the queued agent records its balance refusal", || {
            adapter(core, terminal)?
                .get("key_balance_refusal")?
                .is_object()
                .then_some(())
        })
        .await;
        release.send(()).unwrap();
        fence.await.unwrap();

        let list = team.owner.req("terminal.list", json!({})).await;
        let tab = ok(&list)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == id)
            .unwrap();
        assert_eq!(tab["generation"], generation);
        assert_eq!(tab["waits"]["reason"], "key_balance");
        let detail = task_detail(&mut team.owner, &task).await;
        assert_eq!(detail["queued_dispatches"][0]["op_id"], queued);
        assert_eq!(detail["queued_dispatches"][0]["state"], "queued");
        assert_no_letter(core, &worker);
        Self {
            worker,
            launch,
            task,
            queued,
            wait: tab["waits"]["id"].clone(),
        }
    }

    async fn continue_with(&self, owner: &mut Client) {
        let result = owner
            .req(
                "agent.go_on",
                json!({"terminal_id":self.worker["terminal"]["id"], "id":self.wait}),
            )
            .await;
        // The same wait ID acknowledges an already recorded decision without doing more.
        assert_eq!(ok(&result), &json!({}));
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
