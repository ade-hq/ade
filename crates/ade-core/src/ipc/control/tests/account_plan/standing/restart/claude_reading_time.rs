use super::*;
use crate::ipc::control::tests::account_plan::reading_questions::check_saved_question;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_claude_answer_keeps_the_time_of_its_question() {
    if !require_probe() {
        return;
    }
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let vendor = with_readings(&mut core);
    vendor.says(20, now() + 60 * MINUTE);
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    let (started, launch) = core
        .launch(&mut owner, &project, &account.id, "worker", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    role.reports("UserPromptSubmit", json!({"prompt":"Count the rows"}))
        .await;
    under_lock(&core, || {
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
    });

    let questions = vendor.asked_of(&account);
    vendor.silent.store(true, Ordering::SeqCst);
    let id = account.id.clone();
    let before = now();
    let read = std::thread::spawn(move || service.read_limits_beside_session(&id).unwrap());
    wait("Claude received the quota question", || {
        (vendor.asked_of(&account) > questions).then_some(())
    })
    .await;
    let reached = now();
    wait("the question predates the stop", || {
        (now() > reached).then_some(())
    })
    .await;
    role.reports("StopFailure", json!({"error":"rate_limit"}))
        .await;
    wait("Claude stands at its limit", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    let cut = now();
    vendor.silent.store(false, Ordering::SeqCst);
    read.join().unwrap();
    check_saved_question(&core, &account, before, cut);
}
