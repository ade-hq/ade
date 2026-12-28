//! A Codex answer about the limits that was asked before the account was used up, comes after that
//! and is handled just before a person presses resume.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Late {
    Room,
    NoNumbers,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_with_room_does_not_open_a_used_up_codex_account_to_a_resume() {
    resume_after_a_late_answer(Late::Room).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_without_numbers_does_not_open_a_used_up_codex_account_to_a_resume() {
    resume_after_a_late_answer(Late::NoNumbers).await;
}

async fn resume_after_a_late_answer(late: Late) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let questions = Arc::new(Mutex::new(Vec::new()));
    let seen = questions.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let hold_once = armed.clone();
    let (asked, first_question) = mpsc::channel();
    let (release, held_answer) = mpsc::channel();
    let held_answer = Mutex::new(held_answer);
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method != "account/rateLimits/read" {
            return;
        }
        let at = now();
        seen.lock().unwrap().push(at);
        if hold_once.swap(false, Ordering::SeqCst) {
            asked.send(at).unwrap();
            held_answer.lock().unwrap().recv_timeout(BOUND).unwrap();
        }
    });
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    wait("the fixture account can be read again", {
        let at = now();
        move || (now() > at).then_some(())
    })
    .await;
    armed.store(true, Ordering::SeqCst);
    let reader = service.clone();
    let id = account.id.clone();
    let reading = std::thread::spawn(move || reader.read_account_limits(&id).unwrap());
    let question = first_question.recv_timeout(BOUND).unwrap();
    wait("the question predates the limit", || {
        (now() > question).then_some(())
    })
    .await;

    codex_reaches_limit(&core, &account, &worker, &first).await;
    let full_at = now();
    let shared = service.store_handle().unwrap();
    {
        let _store = shared.lock().unwrap();
        account.reading_at(&core, 100, full_at + 60 * 60_000, full_at);
    }
    print_stored(&core, &account, &worker, "the 100 percent is stored");
    wait("the full reading predates the released answer", || {
        (now() > full_at).then_some(())
    })
    .await;
    if late == Late::NoNumbers {
        fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    }
    release.send(()).unwrap();
    reading.join().unwrap();
    // Nothing that is asked from here on brings numbers.
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();

    let args = team
        .assignment(&worker, "Dispatch to Codex at its limit")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    assert!(launches.try_recv().is_err());

    println!(
        "ADE996 {late:?}: held question {question}, full {full_at}, questions {:?}, press {}",
        questions.lock().unwrap(),
        now()
    );
    print_stored(&core, &account, &worker, "right before the press");
    let before = stored(&core, &account);
    let (resumed, launch) = press(&mut team, &worker, &account, &launches).await;
    print_stored(&core, &account, &resumed, "after the press");
    println!("ADE996 all questions {:?}", questions.lock().unwrap());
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

/// The account's reading as the store has it.
fn stored(core: &Core, account: &Account) -> Value {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let row = store.account(&account.id).unwrap().unwrap();
    json!({
        "reading": row.account.limits,
        "asked_at": store.limits_asked_at(&account.id).unwrap(),
        "stored_at": store.limits_stored_at(&account.id).unwrap(),
    })
}

fn print_stored(core: &Core, account: &Account, role: &Value, when: &str) {
    let own = adapter(core, &role["terminal"]).unwrap_or_default();
    println!(
        "ADE996 {when}: account {}; role generation {} state {} since {} limit {} carried {}",
        stored(core, account),
        role["terminal"]["generation"],
        own["binding"]["state"],
        own["binding"]["state_since"],
        own["binding"]["limit"],
        own["carried_limit"],
    );
}
