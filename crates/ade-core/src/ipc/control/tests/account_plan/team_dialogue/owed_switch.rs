use super::*;
use crate::pty::tests_hook;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_switch_with_an_owed_report_can_retry_the_same_operation() {
    let Some((core, launches, _messages)) = mode_switch_core().await else {
        eprintln!("NOT RUN ADE-976 B1: no qualified managed Claude package");
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let started = owner
        .mutation(
            "agent.start",
            dialogue_start(&pair.project, "claude_code", "dev", "worker"),
            Uuid::now_v7(),
        )
        .await;
    let role = ok(&started);
    let tab = &role["terminal"];
    let terminal = tab["id"].as_str().unwrap();
    let source = launches
        .recv_timeout(BOUND)
        .expect("managed Claude started");
    let identity = core.machine.identity_of(source.pid).expect("live source");
    let mut peer = verified_claude(&core, tab, &source, false).await;
    wait_for_managed_turn(&mut owner, tab, None, |status| {
        status["online"] == true
            && status["current"].is_null()
            && status["queued"] == 0
            && status["approval"].is_null()
    })
    .await;
    let binding = adapter(&core, tab).unwrap()["binding"].clone();
    assert_eq!(binding["state"], "waiting_input");
    assert!(binding["idle_confirmed_at"].is_null());

    let service = core.service();
    let held = core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    report_idle(&mut peer, tab, &source).await;
    // Keep the actual refused report queued after SQLite is free, even on a slow runner.
    wait("the refused idle report", || {
        (tests_hook::owed_report_retry_in(&service.pty, terminal, BOUND * 3) == 1).then_some(())
    })
    .await;
    held.execute_batch("ROLLBACK;").unwrap();
    assert!(adapter(&core, tab).unwrap()["binding"]["idle_confirmed_at"].is_null());

    let op_id = Uuid::now_v7();
    let args = json!({
        "role_id": role["role"]["id"], "expect_generation": tab["generation"],
        "session": "resume", "managed": false, "wait_ms": 5_000,
    });
    let refused = owner.mutation("agent.relaunch", args.clone(), op_id).await;
    assert_eq!(refused["error"]["code"], "not_idle", "{refused}");
    eprintln!("RAN ADE-976 B1 entry: owed report queued, relaunch returned not_idle");
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    let receipts = || -> i64 {
        core.db()
            .query_row(
                "SELECT COUNT(*) FROM operations WHERE op_id = ?1",
                [op_id.to_string()],
                |row| row.get(0),
            )
            .unwrap()
    };
    let picks: i64 = core
        .db()
        .query_row(
            "SELECT COUNT(*) FROM pick_history WHERE op_id = ?1",
            [op_id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(receipts(), 0);
    assert_eq!(picks, 0);
    assert_eq!(
        core.machine.identity_of(source.pid).as_ref(),
        Some(&identity)
    );
    assert!(terminal_generation(&core, tab, 1).is_some());
    assert!(launches.try_recv().is_err());
    assert_no_launch(&core);

    assert_eq!(
        tests_hook::owed_report_retry_in(&service.pty, terminal, Duration::ZERO),
        1
    );
    wait("that same idle report to be written", || {
        (!adapter(&core, tab)?["binding"]["idle_confirmed_at"].is_null()).then_some(())
    })
    .await;
    let resumed = owner.mutation("agent.relaunch", args, op_id).await;
    let successor = ok(&resumed);
    assert_eq!(successor["terminal"]["id"], tab["id"]);
    assert_eq!(successor["terminal"]["generation"], 2);
    assert!(!writes_in_dialogue(successor));
    assert_resume(&last_launch(&core), &pair.first, &source);
    assert_eq!(receipts(), 1);
    eprintln!("RAN ADE-976 B1: owed report, no admission, same-operation resume");
}
