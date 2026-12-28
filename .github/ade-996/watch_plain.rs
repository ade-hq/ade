
/// The scene of `codex_keeps_its_unread_task_at_its_own_limit_on_resume`, where the core's own look
/// at agents standing at a limit asks just before the 100 percent is written. Only that answer is
/// held until the write is done. The program gives no numbers, as in that scene.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cores_own_question_over_the_write_does_not_open_a_used_up_account() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    let questions = Arc::new(Mutex::new(Vec::new()));
    let seen = questions.clone();
    let (asked, first_question) = mpsc::channel();
    let (release, held_answer) = mpsc::channel();
    let held_answer = Mutex::new(held_answer);
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method != "account/rateLimits/read" {
            return;
        }
        let at = now();
        let first = {
            let mut seen = seen.lock().unwrap();
            seen.push(at);
            seen.len() == 1
        };
        if first {
            asked.send(at).unwrap();
            held_answer.lock().unwrap().recv_timeout(BOUND).unwrap();
        }
    });
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let question = first_question.recv_timeout(BOUND).unwrap();
    let full_at = now();
    account.reading_at(&core, 100, full_at + 60 * 60_000, full_at);
    release.send(()).unwrap();
    // It waits for the open question and asks nothing itself within the reading interval.
    let reader = service.clone();
    let id = account.id.clone();
    std::thread::spawn(move || reader.read_account_limits(&id).unwrap())
        .join()
        .unwrap();
    println!("ADE996 the core's own question {question}, full {full_at}");
    used_up_account_at_the_press(&core, team, (&account, &worker, &first), &launches, full_at)
        .await;
    println!("ADE996 all questions {:?}", questions.lock().unwrap());
}

/// The account stands at 100 percent. A later question fails, as without a network, and then a
/// person presses resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_failed_question_does_not_open_a_used_up_account() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let full_at = now();
    account.reading_at(&core, 100, full_at + 60 * 60_000, full_at);
    print_stored(&core, &account, &worker, "the 100 percent is stored");
    wait("the account can be read again", || {
        (now() > full_at + 1).then_some(())
    })
    .await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    let reader = service.clone();
    let id = account.id.clone();
    std::thread::spawn(move || reader.read_account_limits(&id).unwrap())
        .join()
        .unwrap();
    used_up_account_at_the_press(&core, team, (&account, &worker, &first), &launches, full_at)
        .await;
}

async fn used_up_account_at_the_press(
    core: &Core,
    mut team: Team,
    (account, worker, first): (&Account, &Value, &Launch),
    launches: &mpsc::Receiver<Launch>,
    full_at: i64,
) {
    let args = team
        .assignment(worker, "Dispatch to Codex at its limit")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    assert!(launches.try_recv().is_err());
    print_stored(core, account, worker, "right before the press");
    let before = stored(core, account);
    let (resumed, launch) = press(&mut team, worker, account, launches).await;
    print_stored(core, account, &resumed, "after the press");
    assert_eq!(launch.session, first.session);
    assert_eq!(
        launch.args.last(),
        Some(&first.session),
        "Codex must receive no first prompt at its limit: {:?}",
        launch.args
    );
    assert_eq!(
        (
            &before["reading"]["windows"][0]["used_percent"],
            &before["asked_at"]
        ),
        (&json!(100), &json!(full_at)),
        "the late answer must not replace the newer 100 percent: {before}"
    );
}
