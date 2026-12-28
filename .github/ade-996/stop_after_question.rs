//! Shown, not judged: a question asked before the agent stops at its limit answers with room after
//! the stop, and a person presses resume within the minute.
use super::{late_press::stored, *};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_that_was_asked_before_the_stop_meets_a_resume() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let armed = Arc::new(AtomicBool::new(false));
    let questions = Arc::new(AtomicUsize::new(0));
    let (hold_once, counted) = (armed.clone(), questions.clone());
    let (asked, first_question) = mpsc::channel();
    let (release, held_answer) = mpsc::channel();
    let held_answer = Mutex::new(held_answer);
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method != "account/rateLimits/read" {
            return;
        }
        counted.fetch_add(1, Ordering::SeqCst);
        if hold_once.swap(false, Ordering::SeqCst) {
            asked.send(now()).unwrap();
            held_answer.lock().unwrap().recv_timeout(BOUND).unwrap();
        }
    });
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    let shared = service.store_handle().unwrap();
    {
        let _store = shared.lock().unwrap();
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
    }
    armed.store(true, Ordering::SeqCst);
    let reader = service.clone();
    let id = account.id.clone();
    let reading = std::thread::spawn(move || reader.read_account_limits(&id).unwrap());
    let question = first_question.recv_timeout(BOUND).unwrap();
    wait("the question predates the stop", || {
        (now() > question).then_some(())
    })
    .await;
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let stop = adapter(&core, &worker["terminal"]).unwrap()["binding"]["state_since"].clone();
    release.send(()).unwrap();
    reading.join().unwrap();

    let args = team
        .assignment(&worker, "Dispatch to Codex at its limit")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    println!(
        "ADE996 before the press: question {} stop {stop} stored {}",
        timestamp(question),
        stored(&core, &account)
    );
    let before = questions.load(Ordering::SeqCst);
    let mut args = super::stop(&worker);
    args["session"] = json!("resume");
    let answer = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    println!(
        "ADE996 the press: ok {} reason {} questions by the press {} unread after reset {}",
        answer["ok"],
        answer["error"]["details"]["reason"],
        questions.load(Ordering::SeqCst) - before,
        answer["result"]["unread_dispatch_after_reset"],
    );
    if answer["ok"] == true {
        let launch = launches.recv_timeout(BOUND).unwrap();
        println!(
            "ADE996 the start: first prompt {}",
            launch.args.last() != Some(&first.session)
        );
    }
    println!("ADE996 after the press: {}", stored(&core, &account));
}
