//! A Codex answer about the limits that was asked before the account was used up, or in the same
//! instant, comes after that and is handled just before a person presses resume.
use super::*;
use crate::wire::accounts::LimitVerdict;

#[derive(Debug, PartialEq)]
enum Late {
    Room,
    NoNumbers,
}

/// When the used-up window arrives.
#[derive(PartialEq)]
enum Order {
    First,
    Second,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_with_room_does_not_open_a_used_up_codex_account_to_a_resume() {
    resume_after_a_late_answer(Late::Room).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_without_numbers_does_not_open_a_used_up_codex_account_to_a_resume() {
    resume_after_a_late_answer(Late::NoNumbers).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_after_the_used_up_window_of_the_same_instant_does_not_open_codex() {
    resume_after_two_answers_of_the_same_instant(Late::Room, Order::First).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_numbers_after_the_used_up_window_of_the_same_instant_do_not_open_codex() {
    resume_after_two_answers_of_the_same_instant(Late::NoNumbers, Order::First).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_before_the_used_up_window_of_the_same_instant_does_not_open_codex() {
    resume_after_two_answers_of_the_same_instant(Late::Room, Order::Second).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_numbers_before_the_used_up_window_of_the_same_instant_do_not_open_codex() {
    resume_after_two_answers_of_the_same_instant(Late::NoNumbers, Order::Second).await;
}

async fn resume_after_a_late_answer(late: Late) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    // Force one call to the clock's reader at the same point in both arms.
    service.pty.test_park_periodic_gate_checks();
    let arm = std::env::var("ADE1212_LATE_ARM").unwrap();
    let fixed = match arm.as_str() {
        "old" => false,
        "fixed" => true,
        _ => panic!("unknown ADE1212_LATE_ARM: {arm}"),
    };
    let later_questions = Arc::new(AtomicUsize::new(0));
    let questions = later_questions.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let hold_once = armed.clone();
    let (asked, first_question) = mpsc::channel();
    let (release, held_answer) = mpsc::channel();
    let held_answer = Mutex::new(held_answer);
    let released = AtomicBool::new(false);
    let launches = fake_codex_with_requests(&core, move |ctx, method| {
        if method != "account/rateLimits/read" {
            return;
        }
        if hold_once.swap(false, Ordering::SeqCst) {
            asked.send(now()).unwrap();
            held_answer.lock().unwrap().recv_timeout(BOUND).unwrap();
            released.store(true, Ordering::SeqCst);
        } else if released.load(Ordering::SeqCst) {
            questions.fetch_add(1, Ordering::SeqCst);
            if fixed {
                let home = ctx.environment().get(OsStr::new("CODEX_HOME")).unwrap();
                fs::write(Path::new(home).join(TELLS_NO_LIMITS), "").unwrap();
            }
            eprintln!("ADE1212 later request fixed={fixed} at={}", now());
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
    account.reading_at(&core, 100, full_at + 60 * 60_000, full_at);
    wait("the full reading predates the released answer", || {
        (now() > full_at).then_some(())
    })
    .await;
    if late == Late::NoNumbers {
        fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    }
    eprintln!("ADE1212 {arm} {late:?} held_request_at={question} full_at={full_at} RELEASE");
    release.send(()).unwrap();
    reading.join().unwrap();
    eprintln!("ADE1212 after held answer {}", stored(&core, &account));
    service.read_account_limits(&account.id).unwrap();
    eprintln!("ADE1212 after forced answer {}", stored(&core, &account));
    assert_eq!(
        later_questions.load(Ordering::SeqCst),
        1,
        "one post-release question must reach the fixture before the resume"
    );
    if !fixed {
        fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    }

    press_at_the_used_up_window(&core, team, (&account, &worker, &first), &launches, full_at).await;
}

/// Two answers of one millisecond, by the start of their questions and by their own time. The one
/// that comes second can be either.
async fn resume_after_two_answers_of_the_same_instant(other: Late, full_comes: Order) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let full_at = now();
    {
        let shared = service.store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        account.write_reading(&core, 100, full_at + 60 * 60_000, full_at);
        let row = store.account(&account.id).unwrap().unwrap();
        let full = row.account.limits.unwrap();
        let mut second = full.clone();
        match other {
            Late::Room => {
                second.verdict = LimitVerdict::Room;
                second.windows[0].used_percent = Some(20.into());
                second.windows[0].reached = false;
            }
            Late::NoNumbers => {
                second.verdict = LimitVerdict::Unknown;
                second.windows.clear();
            }
        }
        let mut answers = [full, second];
        if full_comes == Order::Second {
            answers.reverse();
        }
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
        let mut row = store.account(&account.id).unwrap().unwrap();
        for answer in answers {
            store
                .save_limit_answer(&mut row, answer, None, full_at, full_at)
                .unwrap();
        }
    }
    press_at_the_used_up_window(&core, team, (&account, &worker, &first), &launches, full_at).await;
}

/// The account was seen used up at `full_at`. A letter comes and the person presses resume.
pub(super) async fn press_at_the_used_up_window(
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

    let before = stored(core, account);
    let (_, launch) = team
        .resume_with_full_limit_confirmation(worker, account, launches)
        .await;
    assert_eq!(launch.session, first.session);
    assert!(launches.try_recv().is_err(), "one press starts once");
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
        "the 100 percent must stay, with its time: {before}"
    );
}

/// The account's reading as the store has it.
pub(super) fn stored(core: &Core, account: &Account) -> Value {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let row = store.account(&account.id).unwrap().unwrap();
    json!({
        "reading": row.account.limits,
        "asked_at": store.limits_asked_at(&account.id).unwrap(),
    })
}
