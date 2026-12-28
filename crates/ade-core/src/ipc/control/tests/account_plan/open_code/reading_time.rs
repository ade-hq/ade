use super::*;
use crate::ipc::control::tests::account_plan::reading_questions::check_saved_question;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_opencode_answer_keeps_the_time_of_its_question() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair {
        project: core.project("team"),
        first: Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false)
            .await,
        second: Account::register(
            &core,
            &mut owner,
            "second",
            AccountClient::ClaudeCode,
            false,
        )
        .await,
    };
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let _peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    on_opencode(&core, &started, &pair);
    core.db()
        .execute("DELETE FROM account_readings", [])
        .unwrap();
    let terminal = started["terminal"]["id"].as_str().unwrap();
    let server = LimitsServer::start(&core, terminal);
    server.answers("200 OK", go_allowance(20, 3_600_000));

    let replies = Arc::clone(&server.says);
    let (is_held, held) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let hold = thread::spawn(move || {
        let _reply = replies.lock().unwrap();
        is_held.send(()).unwrap();
        released.recv_timeout(BOUND).unwrap();
    });
    held.recv_timeout(BOUND).unwrap();
    let id = pair.first.id.clone();
    let service = core.service();
    let before = now();
    let read = thread::spawn(move || service.read_account_limits(&id).unwrap());
    wait("OpenCode received the quota question", || {
        (server.asked() == 1).then_some(())
    })
    .await;
    let reached = now();
    wait("the question predates the cutoff", || {
        (now() > reached).then_some(())
    })
    .await;
    // OpenCode's quota route describes a workspace. Its adapter has no standing quota stop.
    let cut = now();
    release.send(()).unwrap();
    hold.join().unwrap();
    read.join().unwrap();
    check_saved_question(&core, &pair.first, before, cut);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_opencode_quota_identifies_the_program_at_the_handover_deadline() {
    use crate::accounts::handover_deadline;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let _peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    on_opencode(&core, &started, &pair);
    let terminal = started["terminal"]["id"].as_str().unwrap();
    let server = LimitsServer::start(&core, terminal);
    server.answers("200 OK", go_allowance(20, 3_600_000));

    let blocked_reply = server.says.lock().unwrap();
    let id = pair.first.id.clone();
    let service = core.service();
    let (send, result) = mpsc::channel();
    let probe = thread::spawn(move || {
        let answer = handover_deadline::check(Instant::now() + Duration::from_secs(2), || {
            service.read_limits_for_start(&id)
        });
        let _ = send.send(answer.err());
    });
    let start = Instant::now();
    while server.asked() == 0 && start.elapsed() < BOUND {
        thread::sleep(Duration::from_millis(10));
    }
    let asked = server.asked();
    let while_unanswered = result.recv_timeout(Duration::from_secs(4));
    drop(blocked_reply);
    probe.join().unwrap();

    assert_eq!(asked, 1, "OpenCode received the quota request");
    assert_eq!(
        while_unanswered,
        Ok(Some(AccountClient::OpenCode2)),
        "OpenCode's quota read did not report the silent program within the handover budget"
    );
}
