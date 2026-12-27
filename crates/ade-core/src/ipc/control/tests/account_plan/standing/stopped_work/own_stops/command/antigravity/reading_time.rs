use super::*;
use crate::ipc::control::tests::account_plan::reading_questions::check_saved_question;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_antigravity_answer_keeps_the_time_of_its_question() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    let (asked, awaiting) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = Mutex::new(held);
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                asked.send(()).unwrap();
                held.lock().unwrap().recv_timeout(BOUND).unwrap();
                ctx.write_out(&usage()).unwrap();
            }
        }),
    );
    let id = agent.account.id.clone();
    let before = now();
    let read = std::thread::spawn(move || service.check_sign_in(&id, None).unwrap());
    awaiting.recv_timeout(BOUND).unwrap();
    let reached = now();
    wait("Antigravity's question predates the stop", || {
        (now() > reached).then_some(())
    })
    .await;
    agent.reports(
        &core,
        "Stop",
        json!({"terminationReason":"ERROR","error":"Error 429: RESOURCE_EXHAUSTED"}),
    );
    assert_eq!(
        adapter(&core, &agent.terminal).unwrap()["binding"]["state"],
        "at_limit"
    );
    let cut = now();
    release.send(()).unwrap();
    read.join().unwrap();
    check_saved_question(&core, &agent.account, before, cut);
}
