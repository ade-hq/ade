//! Probe: what a person's press is answered with while the left account is read as full.
use super::*;

async fn looked(core: &Core) {
    let service = core.service();
    let running = "recovery_episodes WHERE state IN ('starting', 'verifying', 'watching')";
    for _ in 0..2 {
        let begun = service.recovery.passes_begun();
        wait("a whole pass of the recovery with no try left", || {
            let passed = service.recovery.passes_begun() >= begun + 2;
            (passed && counted_rows(core, running) == 0).then_some(())
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_the_press() {
    let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
    under_lock(&core, || pair.first.reading(&core, 100, reset));
    looked(&core).await;
    eprintln!("ran: first (left) {} second {}", pair.first.id, pair.second.id);
    eprintln!("ran: resume source {:?}", resume_account(&core, &worker));
    let id = &worker.started["role"]["id"];
    let chosen = {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        store.role_choice(id.as_str().unwrap()).unwrap()
    };
    eprintln!("ran: the person's choice for the role {chosen:?}");
    works_again(&core);
    let mut owner = core.owner().await;
    let current = "SELECT current_generation FROM recovery_episodes WHERE closed_at IS NULL";
    let current: i64 = core.db().query_row(current, [], |row| row.get(0)).unwrap();
    let mut order =
        json!({"role_id": id, "expect_generation": current, "session": "resume", "grace_ms": 0});
    let plain = owner
        .mutation("agent.relaunch", order.clone(), Uuid::now_v7())
        .await;
    eprintln!("ran: plain press {}", plain);
    order["by_plan"] = json!(true);
    let planned = owner
        .mutation("agent.relaunch", order, Uuid::now_v7())
        .await;
    eprintln!("ran: by-plan press ok {} error {}", planned["ok"], planned["error"]);
    assert!(now() < reset);
}
