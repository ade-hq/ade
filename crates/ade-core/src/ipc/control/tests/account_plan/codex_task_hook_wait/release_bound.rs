//! A held Codex start that is released above the start bound (ADE-1143). The order of a person on
//! an account they named goes on below the vendor's own stop, and a payer that changed in between
//! starts nobody. The order that waits for room is in the parent file.
use super::*;
use crate::wire::accounts::{AccountSignIn, SignInSource, SignInState};

const FIRST_PAYER: &str = "original@example.invalid";

fn payer_answer(email: &str) -> String {
    json!({"requiresOpenaiAuth":true,
        "account":{"type":"chatgpt","email":email,"planType":"plus"}})
    .to_string()
}

/// The five-hour window, as the stored reading and the stand-in's next answer both say it. The
/// reader stores a reading above the move bound as full.
fn use_window(core: &Core, account: &Account, used: u8, reset: i64) {
    let answer = json!({"rateLimits":{"limitId":"codex","primary":{
        "usedPercent":used, "windowDurationMins":300, "resetsAt":reset / 1000,
    }}});
    fs::write(account.home.join(CODEX_LIMIT_ANSWER), answer.to_string()).unwrap();
    if used > 90 {
        super::super::choice::nearly_used(core, account, used, reset);
    } else {
        account.reading(core, used, reset);
    }
}

struct Scene {
    core: Core,
    launches: mpsc::Receiver<Launch>,
    owner: Client,
    project: String,
    account: Account,
    reset: i64,
}

struct Order {
    task: Value,
    args: Value,
    op: Uuid,
    before: Value,
}

impl Scene {
    /// One Codex subscription with a known payer in the project's plan, at 90% of its window.
    async fn at_90_percent() -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex_with_current_hook(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        fs::write(
            account.home.join(CODEX_ACCOUNT_ANSWER),
            payer_answer(FIRST_PAYER),
        )
        .unwrap();
        {
            let store = core.service().store_handle().unwrap();
            let mut db = store.lock().unwrap();
            let mut row = db.account(&account.id).unwrap().unwrap();
            db.save_live_codex_payer(
                &mut row,
                AccountSignIn {
                    state: SignInState::SignedIn,
                    source: SignInSource::VendorStatus,
                    method: Some("chatgpt".into()),
                    identity: Some(FIRST_PAYER.into()),
                    plan: Some("plus".into()),
                    ..AccountSignIn::default()
                },
                now(),
            )
            .unwrap();
        }
        plan(&core, &project, &[(&account, None)], &[], false);
        let reset = (now() + FIVE_HOURS) / 1000 * 1000;
        use_window(&core, &account, 90, reset);
        Self {
            core,
            launches,
            owner,
            project,
            account,
            reset,
        }
    }

    /// The owner's order, held for the Codex hook approval. `by_plan`: the plan chooses the
    /// account; otherwise the owner names it.
    async fn order(&mut self, by_plan: bool) -> Order {
        let (task, mut args) = start_request(&mut self.owner, &self.project, &self.account).await;
        if by_plan {
            args["by_plan"] = json!(true);
            args.as_object_mut().unwrap().remove("account_id");
        }
        let before = task_assignments(&mut self.owner, &task).await;
        let op = Uuid::now_v7();
        assert_hold(&self.owner.mutation("agent.start", args.clone(), op).await);
        Order {
            task,
            args,
            op,
            before,
        }
    }

    /// The window fills to 99%, and then the hook approval releases the order.
    fn release_at_99_percent(&self) {
        use_window(&self.core, &self.account, 99, self.reset);
        save_hook_approval(&self.account, CURRENT_HASH, true);
    }

    async fn assert_nothing_started(&mut self, order: &Order) {
        assert_eq!(
            task_assignments(&mut self.owner, &order.task).await,
            order.before,
            "the task must stay with its dispatcher"
        );
        assert_no_child_task(self.launches.try_iter());
    }
}

/// Event: a person orders a Codex task on an account they named while it is at 90%, and the hook
/// approval comes when the account is at 99%. The account, the payer and the sign-in are those of
/// the order, so the start goes on without a question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_held_order_on_a_named_account_starts_at_99_percent() {
    let mut scene = Scene::at_90_percent().await;
    let order = scene.order(false).await;
    scene.release_at_99_percent();

    let Scene {
        core,
        launches,
        mut owner,
        ..
    } = scene;
    assert_held_order_starts_once(
        &core,
        &mut owner,
        &launches,
        &order.task,
        order.args,
        order.op,
    )
    .await;
    assert_eq!(held_starts(&mut owner).await, json!([]));
}

/// Event: between the order and the hook approval another person signs in to the account's folder.
/// Neither the person's order nor the plan's starts on the new payer, at any level of the window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_changed_before_the_release_starts_neither_order() {
    for by_plan in [false, true] {
        let mut scene = Scene::at_90_percent().await;
        let order = scene.order(by_plan).await;
        fs::write(
            scene.account.home.join(CODEX_ACCOUNT_ANSWER),
            payer_answer("different@example.invalid"),
        )
        .unwrap();
        scene.release_at_99_percent();

        let blocker = wait_blocker(&scene.core, order.op, "codex_hook_payment_changed").await;
        assert_eq!(blocker["retryable"], false, "by_plan={by_plan}: {blocker}");
        assert_eq!(
            blocker["details"]["account_id"], scene.account.id,
            "by_plan={by_plan}: {blocker}"
        );
        let starts = held_starts(&mut scene.owner).await;
        assert_eq!(starts[0]["state"], "reorder", "by_plan={by_plan}: {starts}");
        scene.assert_nothing_started(&order).await;
    }
}
