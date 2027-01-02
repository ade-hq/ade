use super::*;
use crate::pty::{lifecycle::fail_dispatch_launch, tests_hook::Gate};

const BRIEF: &str = "Count the work again";
const TWO_WAKES: Duration = Duration::from_millis(1_100);

pub(super) struct Parked(Arc<Gate>);

impl Parked {
    pub(super) fn after(receive: mpsc::Receiver<Arc<Gate>>) -> Self {
        let parked = Self(receive.recv_timeout(BOUND).expect("launch fault reached"));
        assert!(parked.0.parks_within(BOUND), "queue pass did not finish");
        parked
    }
}

impl Drop for Parked {
    fn drop(&mut self) {
        self.0.open();
    }
}

async fn ready() -> (Core, Client, Planner, ReturnedWork, Uuid, Value) {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_retry_ms = 500\n",
        Some(account_plan::SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let mut planner = Planner::start(&core, &mut owner).await;
    let work = planner.returned_worker(&core, &mut owner, "worker").await;
    let op = Uuid::now_v7();
    work.queue(&mut planner.lead_client, op, BRIEF).await;
    for role in [&planner.pm, &planner.lead] {
        mutate(&mut owner, "agent.stop", stop(role)).await;
    }
    let stopped = mutate(&mut owner, "core.prepare_window_close", json!({})).await;
    assert_eq!(stopped["failures"], json!([]));
    core.restart();
    let mut owner = core.owner().await;
    let approval = pending_dispatch(
        &mut owner,
        &planner.project,
        &work.task,
        &planner.lead["role"]["id"],
    )
    .await;
    (core, owner, planner, work, op, approval)
}

fn kept_waiting(task: &Value, planner: &Planner, op: Uuid, count: u32) {
    let entry = queue_entry(task, op);
    assert_eq!(entry["state"], "queued", "{entry}");
    assert_eq!(entry["error"]["code"], "internal");
    assert_eq!(entry["error"]["details"]["internal_failures"], count);
    assert!(entry.get("assignment_id").is_none());
    assert_eq!(work_assignments(task).len(), 1);
    assert_eq!(
        task["holder"]["holder"]["role_id"],
        planner.lead["role"]["id"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_resume_keeps_one_internal_failure_then_admits() {
    let (core, mut owner, planner, work, op, approval) = ready().await;
    let fault = fail_dispatch_launch(op, false);
    assert_eq!(
        decide_dispatch(&mut owner, &approval, "approve").await["state"],
        "approved"
    );
    let parked = Parked::after(fault);
    kept_waiting(&detail(&mut owner, &work.task).await, &planner, op, 1);
    assert!(core.launches.try_recv().is_err());
    drop(parked);
    assert!(matches!(
        core.launches.recv_timeout(TWO_WAKES),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));

    let resumed = core
        .launches
        .recv_timeout(BOUND)
        .expect("ordinary queue wake");
    assert_resume(&work.launch, &resumed, BRIEF);
    let task = settled(&mut owner, &work.task, op, "admitted").await;
    let entry = queue_entry(&task, op);
    assert!(entry.get("error").is_none());
    assert_eq!(work_assignments(&task).len(), 2);
    let notice = settlement_notice(&mut owner, &planner, op).await;
    assert_eq!(notice["result"], "admitted");
    assert_eq!(notice["assignment_id"], entry["assignment_id"]);
    assert!(core.launches.recv_timeout(TWO_WAKES).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_resume_refuses_the_third_consecutive_internal_failure() {
    let (core, mut owner, planner, work, op, approval) = ready().await;
    let first = fail_dispatch_launch(op, false);
    assert_eq!(
        decide_dispatch(&mut owner, &approval, "approve").await["state"],
        "approved"
    );
    let first = Parked::after(first);
    kept_waiting(&detail(&mut owner, &work.task).await, &planner, op, 1);

    let second = fail_dispatch_launch(op, false);
    drop(first);
    let second = Parked::after(second);
    kept_waiting(&detail(&mut owner, &work.task).await, &planner, op, 2);

    let third = fail_dispatch_launch(op, false);
    drop(second);
    let third = Parked::after(third);
    let task = settled(&mut owner, &work.task, op, "refused").await;
    let entry = queue_entry(&task, op);
    assert_eq!(entry["error"]["code"], "internal");
    assert!(entry.get("assignment_id").is_none());
    assert_eq!(work_assignments(&task).len(), 1);
    assert_eq!(
        settlement_notice(&mut owner, &planner, op).await["result"],
        "refused"
    );
    drop(third);
    assert!(core.launches.recv_timeout(TWO_WAKES).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_resume_never_repeats_a_launch_after_admission() {
    let (core, mut owner, planner, work, op, approval) = ready().await;
    let fault = fail_dispatch_launch(op, true);
    assert_eq!(
        decide_dispatch(&mut owner, &approval, "approve").await["state"],
        "approved"
    );
    let parked = Parked::after(fault);
    let resumed = core.launches.recv_timeout(BOUND).expect("admitted launch");
    assert_resume(&work.launch, &resumed, BRIEF);
    let task = settled(&mut owner, &work.task, op, "admitted").await;
    let entry = queue_entry(&task, op);
    assert!(entry.get("error").is_none());
    assert_eq!(work_assignments(&task).len(), 2);
    let notice = settlement_notice(&mut owner, &planner, op).await;
    assert_eq!(notice["result"], "admitted");
    assert_eq!(notice["assignment_id"], entry["assignment_id"]);
    drop(parked);
    assert!(core.launches.recv_timeout(TWO_WAKES).is_err());
    assert_eq!(
        queue_entry(&detail(&mut owner, &work.task).await, op),
        entry
    );
    assert_eq!(settlement_notice(&mut owner, &planner, op).await, notice);
}
