use std::io::Write as _;

use super::*;
use crate::wire::accounts::parse_limit_timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    BeforeLimit,
    AfterLimit,
    KeptFromOlderBuild,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_asked_before_the_limit_does_not_send_codex_on() {
    check(Question::BeforeLimit).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_asked_after_the_limit_can_send_codex_on() {
    check(Question::AfterLimit).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_kept_from_an_older_build_does_not_send_codex_on() {
    check(Question::KeptFromOlderBuild).await;
}

async fn check(question: Question) {
    // Drive the standing passes explicitly while the first answer is held.
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (asked, first_asked) = mpsc::channel();
    let (answer, release_answer) = mpsc::channel();
    let (answer_again, release_next_answer) = mpsc::channel();
    let release_answer = Mutex::new(release_answer);
    let release_next_answer = Mutex::new(release_next_answer);
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method != "account/rateLimits/read" {
            return;
        }
        let pending = match seen.fetch_add(1, Ordering::SeqCst) {
            0 => {
                asked.send(now()).unwrap();
                &release_answer
            }
            1 => &release_next_answer,
            _ => return,
        };
        let _ = pending.lock().unwrap().recv_timeout(BOUND);
    });
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "first").await;
    account.catalogue(&["gpt-6.2-sol"]);
    super::super::super::paid_sign_in::trust_hooks(&core, &account);
    five_hour(&core, &account, (20, now() + 60 * MINUTE), now() - 1000);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = started["terminal"].clone();
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, &terminal, &launch, false).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer: core.owner().await,
    };
    allow(&mut owner, &role, "ade", &["reset"], 0).await;

    let path = account.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        role.launch.session
    ));
    let event = |kind: &str, error: Value| {
        let data = json!({"type":"event_msg","timestamp":timestamp(now()),
            "payload":{"type":kind,"turn_id":"turn","error":error}});
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{data}").unwrap();
    };
    event("task_started", Value::Null);
    wait("the Codex turn starts", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;
    let before = question == Question::BeforeLimit;
    let stopped = if before {
        None
    } else {
        Some(stop_after_question(&core, &role, &event).await)
    };
    let reader = service.clone();
    let id = account.id.clone();
    let reading = std::thread::spawn(move || reader.read_account_limits(&id).unwrap());
    let asked = first_asked.recv_timeout(BOUND).unwrap();
    let stopped = if let Some(stopped) = stopped {
        assert!(stopped <= asked);
        stopped
    } else {
        wait("the question predates the limit", || {
            (now() > asked).then_some(())
        })
        .await;
        let stopped = stop_after_question(&core, &role, &event).await;
        assert!(asked < stopped);
        stopped
    };
    answer.send(()).unwrap();
    let reading = reading.join().unwrap().reading.unwrap();
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "only the held answer was asked for"
    );
    assert_eq!(
        reading.windows[0].used_percent.as_ref().unwrap().as_u64(),
        Some(20)
    );
    let saved: i64 = core
        .db()
        .query_row(
            "SELECT read_at FROM account_readings WHERE account_id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(saved >= stopped);
    if question == Question::KeptFromOlderBuild {
        under_lock(&core, || {
            core.db()
                .execute(
                    "UPDATE account_readings SET reading = json_remove(reading, '$.asked_at')
                     WHERE account_id = ?1",
                    [&account.id],
                )
                .unwrap();
        });
    }
    wait("the next read is due", || (now() > saved).then_some(())).await;
    let looked = service.pty.limit_looks();
    let runtime = tokio::runtime::Handle::current();
    let observer = service.clone();
    let look = std::thread::spawn(move || {
        let _runtime = runtime.enter();
        observer.pty.look_at_limits(&observer);
    });
    wait("the standing pass or its next question", || {
        (service.pty.limit_looks() > looked || count.load(Ordering::SeqCst) > 1).then_some(())
    })
    .await;
    let proved = traced(&core, PROVED) > 0;
    let questions = count.load(Ordering::SeqCst);
    println!(
        "ADE996 {question:?} asked={asked} stop={stopped} read_at={} saved={saved} percent=20 proved={proved} questions={questions}",
        reading.read_at,
    );
    match question {
        Question::AfterLimit => {
            assert!(proved, "a question after the stop must prove room");
            assert_eq!(questions, 1);
        }
        Question::BeforeLimit | Question::KeptFromOlderBuild => {
            assert!(
                !proved,
                "an answer without a question since the stop must not prove room"
            );
            assert!(launches.try_recv().is_err(), "Codex must stay at its limit");
            assert_eq!(questions, 2, "the core must ask again");
            answer_again.send(()).unwrap();
        }
    }
    look.join().unwrap();
    service.pty.look_at_limits(&service);
    assert!(
        traced(&core, PROVED) > 0,
        "the fresh answer must prove room"
    );
    service.pty.age_reset_proofs(MINUTE + 1000);
    service.pty.look_at_limits(&service);
    let resumed = launches
        .recv_timeout(BOUND)
        .expect("a question after the stop sends Codex on");
    assert_eq!(resumed.session, role.launch.session);
}

async fn stop_after_question(core: &Core, role: &Role, event: &impl Fn(&str, Value)) -> i64 {
    event(
        "task_complete",
        json!({"codex_error_info":"usage_limit_exceeded"}),
    );
    wait("the Codex turn is cut off", || {
        let read = adapter(core, &role.terminal)?;
        (read["binding"]["state"] == "at_limit" && read["turn"]["end"]["processes"] == "nothing")
            .then_some(())
    })
    .await;
    parse_limit_timestamp(
        adapter(core, &role.terminal).unwrap()["binding"]["state_since"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}
