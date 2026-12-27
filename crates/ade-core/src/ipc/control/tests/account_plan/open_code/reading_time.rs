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
