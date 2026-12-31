//! A question about the limits of a Codex account that failed: what it may take from the last answer.
use super::{
    late_press::{press_at_the_used_up_window, stored},
    *,
};

pub(super) const HOUR: i64 = 60 * 60_000;

#[derive(Clone, Copy)]
pub(super) enum Failure {
    /// Codex runs and says that it could not ask, as without a network.
    NoNetwork,
    /// Codex says nothing until the core gives the question up.
    Silent,
}

/// The program that is asked for the limits.
pub(super) struct Program {
    fails: Arc<AtomicBool>,
    questions: Arc<AtomicUsize>,
}

impl Program {
    pub(super) fn start(core: &Core, failure: Failure) -> (Self, mpsc::Receiver<Launch>) {
        Self::start_with(core, failure, |_, _| {})
    }

    pub(super) fn start_with(
        core: &Core,
        failure: Failure,
        on_launch: impl Fn(u32, bool) + Send + Sync + 'static,
    ) -> (Self, mpsc::Receiver<Launch>) {
        let program = Self {
            fails: Default::default(),
            questions: Default::default(),
        };
        let (fails, questions) = (program.fails.clone(), program.questions.clone());
        let service = Arc::downgrade(&core.service());
        let launches = fake_codex_with(
            core,
            move |ctx, method| {
                if method != "account/rateLimits/read" {
                    return;
                }
                let _program = service
                    .upgrade()
                    .map(|core| core.stop_probe("program_question"));
                questions.fetch_add(1, Ordering::SeqCst);
                if !fails.load(Ordering::SeqCst) {
                    return;
                }
                match failure {
                    Failure::NoNetwork => {
                        let error =
                            json!({"code":-32603,"message":"failed to fetch codex rate limits"});
                        let answer = json!({"id":1,"error":error});
                        let _ = ctx.write_out(format!("{answer}\n").as_bytes());
                    }
                    Failure::Silent => {
                        while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                            ctx.next_event(true, BOUND)
                        {}
                    }
                }
            },
            on_launch,
        );
        (program, launches)
    }

    pub(super) fn fail(&self, account: &Account) {
        fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
        self.fails.store(true, Ordering::SeqCst);
    }

    fn answer(&self, account: &Account) {
        self.fails.store(false, Ordering::SeqCst);
        fs::remove_file(account.home.join(TELLS_NO_LIMITS)).unwrap();
    }

    pub(super) fn questions(&self) -> usize {
        self.questions.load(Ordering::SeqCst)
    }
}

fn core(settings: &str) -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("recovery_tick_ms = 600000\nvendor_command_timeout_ms = 4000\n{settings}"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

/// The account's last answer, given at `at`.
pub(super) fn answered(
    core: &Core,
    account: &Account,
    percent: u8,
    reset: Option<i64>,
    at: i64,
) -> Value {
    {
        let shared = core.service().store_handle().unwrap();
        let _store = shared.lock().unwrap();
        account.write_reading(core, percent, reset.unwrap_or(at), at);
        if reset.is_none() {
            core.db()
                .execute(
                    "UPDATE account_readings
                     SET reading = json_set(reading, '$.windows[0].resets_at', NULL)
                     WHERE account_id = ?1",
                    [&account.id],
                )
                .unwrap();
        }
    }
    let last = stored(core, account);
    assert_eq!(last["asked_at"], at);
    last
}

fn read(core: &Core, account: &Account) {
    let service = core.service();
    let id = account.id.clone();
    std::thread::spawn(move || service.read_account_limits(&id).unwrap())
        .join()
        .unwrap();
}

pub(super) async fn after(at: i64) {
    wait("the clock moves on", || (now() > at).then_some(())).await;
}

/// The reading as the page about the limits gets it.
async fn shown(owner: &mut Client, account: &Account) -> Value {
    let limits = owner.req("usage.limits", json!({})).await;
    let accounts = ok(&limits)["accounts"].as_array().unwrap();
    let row = accounts
        .iter()
        .find(|row| row["account_id"] == account.id.as_str())
        .unwrap();
    row["reading"].clone()
}

/// The 100 percent is `old` milliseconds old when the question fails.
async fn resume_after_a_failed_question(kind: Failure, old: i64) {
    let core = core("reading_min_interval_ms = 1\n");
    core.service().pty.test_queue_turn_gates();
    core.service().pty.test_park_periodic_gate_checks();
    let (program, launches) = Program::start(&core, kind);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    program.fail(&account);
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let full_at = now() - old;
    answered(&core, &account, 100, Some(full_at + HOUR), full_at);
    after(full_at + 1).await;
    let asked = program.questions();
    read(&core, &account);
    assert_eq!(program.questions(), asked + 1);

    press_at_the_used_up_window(&core, team, (&account, &worker, &first), &launches, full_at).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_without_a_network_does_not_open_a_used_up_codex_account_to_a_resume() {
    resume_after_a_failed_question(Failure::NoNetwork, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_question_does_not_open_an_account_used_up_ten_minutes_ago_to_a_resume() {
    resume_after_a_failed_question(Failure::NoNetwork, 10 * 60_000).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_codex_does_not_open_a_used_up_account_to_a_resume() {
    resume_after_a_failed_question(Failure::Silent, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_answer_after_a_failed_question_opens_the_account_to_a_resume() {
    let core = core("reading_min_interval_ms = 1\n");
    core.service().pty.test_queue_turn_gates();
    core.service().pty.test_park_periodic_gate_checks();
    let (program, launches) = Program::start(&core, Failure::NoNetwork);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    program.fail(&account);
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let full_at = now();
    answered(&core, &account, 100, Some(full_at + HOUR), full_at);
    after(full_at + 1).await;
    read(&core, &account);
    program.answer(&account);
    after(now() + 1).await;
    read(&core, &account);
    let args = team
        .assignment(&worker, "Dispatch to Codex with room again")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");

    // There is nothing to ask the person, and the letter goes along.
    let (_, launch) = team.resume(&worker, &launches).await;
    assert_eq!(launch.session, first.session);
    assert!(launches.try_recv().is_err(), "one press starts once");
    assert!(
        first_message(&launch).unwrap().contains("ade mail inbox"),
        "{:?}",
        launch.args
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_codex_answer_after_a_failed_question_replaces_the_used_up_window() {
    let core = core("reading_min_interval_ms = 1\n");
    let (program, _launches) = Program::start(&core, Failure::NoNetwork);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "own").await;
    for dated in [true, false] {
        let full_at = now();
        let reset = dated.then_some(full_at + HOUR);
        let full = answered(&core, &account, 100, reset, full_at);
        program.fail(&account);
        after(full_at + 1).await;
        read(&core, &account);
        assert_eq!(stored(&core, &account), full, "dated {dated}");
        let shown = self::shown(&mut owner, &account).await;
        assert_eq!(shown["read_at"], timestamp(full_at), "{shown}");
        assert_eq!(shown["no_new_data"], true, "{shown}");

        // A top-up, or a reset before the announced time.
        program.answer(&account);
        after(now() + 1).await;
        read(&core, &account);
        let room = stored(&core, &account);
        assert_eq!(room["reading"]["windows"][0]["used_percent"], 20, "{room}");
        assert!(room["asked_at"].as_i64().unwrap() > full_at, "{room}");
        let shown = self::shown(&mut owner, &account).await;
        assert!(shown.get("no_new_data").is_none(), "{shown}");
        after(now()).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_codex_question_takes_away_a_reading_that_holds_nothing() {
    let core = core("reading_min_interval_ms = 1\n");
    let (program, _launches) = Program::start(&core, Failure::NoNetwork);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "own").await;
    program.fail(&account);
    // A used-up window after its reset, and one with room.
    for (percent, left) in [(100, -1), (80, HOUR)] {
        let at = now();
        answered(&core, &account, percent, Some(at + left), at);
        after(at + 1).await;
        read(&core, &account);
        let taken = stored(&core, &account);
        assert_eq!(taken["reading"]["verdict"], "unknown", "{taken}");
        assert_eq!(taken["reading"]["windows"], json!([]), "{taken}");
        after(now()).await;
    }
}

/// What is kept has an old time. The minute goes by the question that failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_codex_question_holds_the_next_one_back_for_a_minute() {
    let core = core("reading_min_interval_ms = 60000\n");
    let service = core.service();
    let (program, _launches) = Program::start(&core, Failure::NoNetwork);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "own").await;
    program.fail(&account);
    let full_at = now() - 2 * 60_000;
    let full = answered(&core, &account, 100, Some(full_at + HOUR), full_at);
    let stop = now();
    after(stop).await;
    let asked = program.questions();
    read(&core, &account);
    assert_eq!(program.questions(), asked + 1);
    read(&core, &account);
    let after_stop = |since| {
        let (service, id) = (service.clone(), account.id.clone());
        std::thread::spawn(move || {
            service.read_limits_for_start(&id).unwrap();
            service.read_limits_after_stop(&id, since).unwrap();
        })
        .join()
        .unwrap();
    };
    after_stop(stop);
    assert_eq!(program.questions(), asked + 1, "nobody asks again so soon");
    let next = now();
    after(next).await;
    after_stop(next);
    assert_eq!(program.questions(), asked + 2, "a later stop asks anew");
    assert_eq!(stored(&core, &account), full);
}

/// Codex named no reset with its 100 percent, and that was ten minutes ago.
async fn used_up_without_a_reset(
    core: &Core,
) -> (
    Program,
    mpsc::Receiver<Launch>,
    Team,
    (Account, Value, Launch),
    i64,
) {
    core.service().pty.test_queue_turn_gates();
    core.service().pty.test_park_periodic_gate_checks();
    let (program, launches) = Program::start(core, Failure::NoNetwork);
    let mut team = Team::start(core).await;
    let (account, worker, first) = team.codex(core, &launches).await;
    program.fail(&account);
    codex_reaches_limit(core, &account, &worker, &first).await;
    let full_at = now() - 10 * 60_000;
    answered(core, &account, 100, None, full_at);
    (program, launches, team, (account, worker, first), full_at)
}

/// The worker's tab as the window gets it.
async fn tab(team: &mut Team, worker: &Value) -> Value {
    let listed = team
        .owner
        .req("terminal.list", json!({"project_id":team.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let id = &worker["terminal"]["id"];
    tabs.iter().find(|tab| tab["id"] == *id).unwrap().clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_used_up_without_a_reset_is_asked_about_at_any_age() {
    let core = core("reading_min_interval_ms = 1\n");
    let (program, launches, mut team, (account, worker, first), full_at) =
        used_up_without_a_reset(&core).await;
    let full = stored(&core, &account);
    let asked = program.questions();
    let args = team
        .assignment(&worker, "Dispatch to Codex used up without a date")
        .await;
    let given = dispatch(&mut team.owner, args).await;
    assert!(ok(&given)["assignment_id"].is_string(), "{given}");
    assert!(launches.try_recv().is_err());

    let mut args = stop(&worker);
    args["session"] = json!("resume");
    let refused = team
        .owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert!(launches.try_recv().is_err(), "started without a question");
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_eq!(
        details["confirm_full_limit"],
        json!({"read_at":timestamp(full_at),"may_charge_extra":true,"stale_undated":true}),
        "the question gives the time of the last good answer: {refused}"
    );
    assert!(details["resets_at"].is_null(), "{refused}");
    assert!(program.questions() > asked, "the press asks Codex first");
    assert_eq!(stored(&core, &account), full);
    let stopped = tab(&mut team, &worker).await;
    assert_eq!(stopped["agent"]["state"], "at_limit", "{stopped}");
    assert!(
        stopped["agent"]["limit"]["resets_at"].is_null(),
        "nobody named a date: {stopped}"
    );

    let (resumed, launch) = team
        .resume_with_full_limit_confirmation(&worker, &account, &launches)
        .await;
    assert_eq!(launch.session, first.session);
    assert!(launches.try_recv().is_err(), "one press starts once");
    assert_eq!(
        launch.args.last(),
        Some(&first.session),
        "Codex must receive no first prompt at its limit: {:?}",
        launch.args
    );
    assert!(
        resumed["terminal"]["agent"]["limit"]["resets_at"].is_null(),
        "nobody named a date: {resumed}"
    );
    assert_eq!(stored(&core, &account), full);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_good_answer_at_the_press_opens_an_account_used_up_without_a_reset() {
    let core = core("reading_min_interval_ms = 1\n");
    let (program, launches, mut team, (account, worker, first), full_at) =
        used_up_without_a_reset(&core).await;
    program.answer(&account);

    // Nobody is asked: Codex says that there is room.
    let (_, launch) = team.resume(&worker, &launches).await;
    assert_eq!(launch.session, first.session);
    assert!(launches.try_recv().is_err(), "one press starts once");
    let room = stored(&core, &account);
    assert_eq!(room["reading"]["windows"][0]["used_percent"], 20, "{room}");
    assert!(room["asked_at"].as_i64().unwrap() > full_at, "{room}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswered_start_read_keeps_a_stale_full_window_and_is_not_repeated() {
    let core = core("reading_min_interval_ms = 60000\n");
    let (program, _launches) = Program::start(&core, Failure::NoNetwork);
    let mut owner = core.owner().await;
    let account = Account::create_codex(&mut owner, "full").await;
    let reset = (now() / 1000 + 3600) * 1000;
    let file = account.home.join(CODEX_LIMIT_ANSWER);
    let reply = json!({"rateLimits":{"limitId":"codex",
        "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset / 1000},
        "credits":{"hasCredits":false,"balance":"0","unlimited":false}
    }});
    fs::write(&file, reply.to_string()).unwrap();
    let service = core.service();
    let id = account.id.clone();
    let since = now();
    tokio::task::spawn_blocking(move || service.read_limits_after_stop(&id, since).unwrap())
        .await
        .unwrap();
    let at = now() - 10 * 60_000;
    answered(&core, &account, 100, Some(reset), at);
    program.fail(&account);
    let questions = program.questions();
    for _ in 0..2 {
        let service = core.service();
        let id = account.id.clone();
        tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).unwrap())
            .await
            .unwrap();
    }
    assert_eq!(
        stored(&core, &account)["reading"]["verdict"],
        "full",
        "the refused probe must leave the account exhausted"
    );
    let (json, unconfirmed): (String, Option<bool>) = core
        .db()
        .query_row(
            "SELECT reading, json_extract(extra_charge_evidence, '$.program.unconfirmed')
         FROM account_readings JOIN accounts ON accounts.id = account_readings.account_id
         WHERE account_id = ?1",
            [&account.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let kept: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(unconfirmed, Some(true), "{kept}");
    assert_eq!(program.questions() - questions, 1, "{kept}");
    assert_eq!(kept["windows"][0]["used_percent"], 100, "{kept}");
    assert_eq!(kept["read_at"], timestamp(at), "{kept}");
    assert_eq!(kept["failure"], "no_reading", "{kept}");
    assert!(kept["failed_asked_at"].as_i64().is_some(), "{kept}");
    assert_no_launch(&core);
}
