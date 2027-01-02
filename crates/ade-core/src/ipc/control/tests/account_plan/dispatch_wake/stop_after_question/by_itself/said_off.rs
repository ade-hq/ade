//! Claude Code said shortly before the window opened that nothing is charged past the plan. An
//! agent has stopped at the limit there without a date, and the one question brings no answer.
use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::{
    recorded_claude_reply, store_program_no,
};

mod reserve;

/// How long such a word counts.
const FRESH: i64 = 300_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reply {
    /// The client ends at once without a word.
    EndsAtOnce,
    /// It says nothing and stays for longer than the core waits.
    Hangs,
    /// It says something that adehq cannot read.
    Unreadable,
    /// It says anew that nothing is charged. Meanwhile another session has told the limits, as they
    /// were before the stop, so of this answer adehq keeps the word on charges alone.
    SaysOff,
    /// It says that the limit is used up, and that nothing is charged.
    UsedUp,
}

/// The last numbers of the account, from before the stop.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Numbers {
    /// As the case finds them.
    Unwritten,
    /// Between the start reserve and the vendor's own stop.
    NinetyNine,
    NinetyNineWithHundredPercentThreshold,
    UsedUp,
    /// The vendor has refused work there, whatever its percent.
    Refused,
}

/// How long a word counts where the first one is to be too old, and how old that one is.
const SHORT: i64 = 2_000;
const COPY: i64 = 4_000;

const SILENT: [Reply; 2] = [Reply::EndsAtOnce, Reply::Hangs];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Nothing,
    /// The word is too old before the question, or becomes so while the client is asked.
    Old,
    GrowsOld,
    /// Somebody signs in outside adehq, before the question or while the client is asked.
    SignInBefore,
    SignInMeanwhile,
    /// Another version of the client is installed while it is asked.
    Version,
    /// The vendor has charged past the plan on this sign-in before.
    Contradicted,
    /// The person says that work past the plan may cost money, before the question or while the
    /// client is asked.
    PossibleBefore,
    PossibleMeanwhile,
    /// The vendor has never said anything about charges.
    NoWord,
    /// The same, and its first word is one from the client's copy, which is too old by now.
    NoWordThenOld,
    /// The same, and while the client is asked an answer from before tells of charges.
    NoWordThenCharged,
}

/// What the client does when it is asked. Until `questions` begins it answers as always.
struct Vendor {
    asked_for: Mutex<Option<(Reply, Change, i64)>>,
    questions: Mutex<Vec<i64>>,
    release_silent: AtomicBool,
    /// The person has answered while the client was asked.
    answered: AtomicBool,
}

impl Vendor {
    fn install(core: &mut Core) -> Arc<Self> {
        let vendor = Arc::new(Self {
            asked_for: Mutex::default(),
            questions: Mutex::default(),
            release_silent: AtomicBool::new(false),
            answered: AtomicBool::new(false),
        });
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let claude = core.root.path().canonicalize().unwrap().join("bin/claude");
        let (state, program) = (vendor.clone(), claude.clone());
        core.machine.register_program(
            claude,
            Arc::new(move |ctx: ProcCtx, args| {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let home = home.map(PathBuf::from);
                if args == ["--version"] {
                    ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
                    return;
                }
                if args == ["auth", "status"] {
                    let status = json!({"authMethod":"claude.ai", "configDirectory":home});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                    return;
                }
                if claude_answers::asked(&args) {
                    let asked_for = *state.asked_for.lock().unwrap();
                    let Some((reply, change, word_ends)) = asked_for else {
                        claude_answers::answer(&ctx);
                        return;
                    };
                    let Some(request) = claude_answers::request(&ctx) else {
                        return;
                    };
                    state.questions.lock().unwrap().push(now());
                    match change {
                        Change::SignInMeanwhile => signs_in(home.as_ref().unwrap()),
                        Change::Version => fs::write(&program, "another version").unwrap(),
                        _ => {}
                    }
                    match reply {
                        Reply::EndsAtOnce => {
                            let waits = || match change {
                                Change::GrowsOld => now() <= word_ends,
                                Change::PossibleMeanwhile => {
                                    !state.answered.load(Ordering::Acquire)
                                }
                                _ => false,
                            };
                            while waits() {
                                if matches!(
                                    ctx.next_event(true, Duration::from_millis(10)),
                                    Ok(Event::Eof | Event::Signal(_)) | Err(_)
                                ) {
                                    return;
                                }
                            }
                            ctx.exit(1);
                        }
                        Reply::Hangs => {
                            while !state.release_silent.load(Ordering::Acquire)
                                && let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                                    ctx.next_event(true, Duration::from_millis(20))
                            {
                            }
                        }
                        Reply::SaysOff => {
                            while !state.answered.load(Ordering::Acquire) {
                                if matches!(
                                    ctx.next_event(true, Duration::from_millis(10)),
                                    Ok(Event::Eof | Event::Signal(_)) | Err(_)
                                ) {
                                    return;
                                }
                            }
                            let age = if change == Change::NoWordThenOld {
                                COPY
                            } else {
                                0
                            };
                            let limits = claude_answers::Limits::recorded(now() - age);
                            let (mut answer, kept) = limits.told();
                            answer["response"]["response"]["rate_limits"]["extra_usage"] =
                                json!({"is_enabled": false});
                            claude_answers::keep(&ctx, kept);
                            claude_answers::reply(&ctx, &request, answer);
                        }
                        Reply::UsedUp => {
                            let mut limits = claude_answers::Limits::recorded(now());
                            limits.five_hour = (100, now() + HOUR);
                            let (answer, kept) = recorded_claude_reply(limits, json!(false));
                            claude_answers::keep(&ctx, kept);
                            claude_answers::reply(&ctx, &request, answer);
                        }
                        Reply::Unreadable => {
                            let _ = ctx.write_out(b"{\"type\":\"another-answer\"}\n");
                        }
                    }
                    return;
                }
                let session = args
                    .windows(2)
                    .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: Arc::default(),
                })
                .unwrap();
                while !matches!(
                    ctx.next_event(true, BOUND),
                    Ok(Event::Eof | Event::Signal(_)) | Err(_)
                ) {}
            }),
        );
        vendor
    }
}

fn signs_in(home: &Path) {
    fs::write(home.join(".credentials.json"), "{\"another\":\"sign-in\"}").unwrap();
}

/// What became of the agent, and the account as the page has it.
struct Opened {
    vendor: Arc<Vendor>,
    core: Core,
    terminal: Value,
    line: Value,
    account: Value,
}

async fn opens(reply: Reply, change: Change) -> Opened {
    opens_where(reply, change, "unknown").await
}

async fn says(page: &mut Client, account: &Account, overage: &str) {
    let answer = json!({"account_id":account.id, "overage":overage});
    ok(&page.req("account.update", answer).await);
}

/// `person`: what the person has answered about extra charges before the window opens.
async fn opens_where(reply: Reply, change: Change, person: &str) -> Opened {
    opens_at(reply, change, person, Numbers::Unwritten).await
}

async fn seed_vendor(
    core: &Core,
    account: &Account,
    change: Change,
    numbers: Numbers,
    before_the_stop: i64,
) -> i64 {
    after(now()).await;
    let word = match change {
        Change::Old => now() - FRESH - 1,
        // The core restarts and asks in this time, and waits for longer than it.
        Change::GrowsOld => now() - FRESH + 4_500,
        _ => now(),
    };
    store_program_no(core, account, word);
    match numbers {
        Numbers::Unwritten => {}
        Numbers::NinetyNine | Numbers::NinetyNineWithHundredPercentThreshold | Numbers::Refused => {
            account.reading_at(core, 99, now() + HOUR, before_the_stop);
        }
        Numbers::UsedUp => account.reading_at(core, 100, now() + HOUR, before_the_stop),
    }
    if numbers == Numbers::Refused {
        under_lock(core, || {
            let changed = core.db().execute(
                "UPDATE account_readings SET reading = json_set(reading, '$.verdict', 'full',
                    '$.windows[0].reached', json('true')) WHERE account_id = ?1",
                [&account.id],
            );
            assert_eq!(changed.unwrap(), 1);
        });
    }
    word
}

async fn opens_at(reply: Reply, change: Change, person: &str, numbers: Numbers) -> Opened {
    let fresh = match change {
        Change::NoWordThenOld => SHORT,
        _ => FRESH,
    };
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("recovery_tick_ms = 600000\nlimit_fresh_ms = {fresh}\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let before_the_stop = now();
    let vendor = Vendor::install(&mut core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    if numbers == Numbers::NinetyNineWithHundredPercentThreshold {
        project_threshold_at_vendor_limit(&core, &project);
    }
    let account =
        Account::register(&core, &mut owner, "work", AccountClient::ClaudeCode, false).await;
    let (started, launch) = core
        .launch(&mut owner, &project, &account.id, "worker", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&core, &terminal, &launch, false).await;
    for (event, payload) in [
        ("UserPromptSubmit", json!({"prompt":"Work"})),
        ("StopFailure", json!({"error":"rate_limit"})),
    ] {
        let mut payload = payload;
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(launch.session);
        hook(&mut peer, &terminal, event, payload).await;
    }
    wait("Claude stops without a date", || {
        let binding = adapter(&core, &terminal)?["binding"].clone();
        (binding["state"] == "at_limit" && binding["limit"]["resets_at"].is_null()).then_some(())
    })
    .await;
    idle(&core, &mut peer, &terminal, &launch).await;
    let person = match change {
        Change::PossibleBefore => "possible",
        _ => person,
    };
    let closed = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
    let word = seed_vendor(&core, &account, change, numbers, before_the_stop).await;
    if person != "unknown" {
        // The closing core no longer accepts account.update. Seed its answer only
        // after the worker has stopped, so it cannot trigger a competing gate stop.
        let service = core.service();
        let store = service.store_handle().unwrap();
        let principal = crate::ipc::owner_principal(crate::wire::common::AuthScheme::Peer);
        let args =
            serde_json::from_value(json!({"account_id":account.id, "overage":person})).unwrap();
        service.update_account(&store, &principal, &args).unwrap();
        let stored = store.lock().unwrap().account(&account.id).unwrap().unwrap();
        assert_eq!(json!(stored.account.overage), person);
    }

    match change {
        Change::NoWord | Change::NoWordThenOld | Change::NoWordThenCharged => {
            under_lock(&core, || {
                let changed = core.db().execute(
                    "UPDATE accounts SET extra_charge_evidence =
                    json_remove(extra_charge_evidence, '$.program') WHERE id = ?1",
                    [&account.id],
                );
                assert_eq!(changed.unwrap(), 1);
            })
        }
        Change::SignInBefore => {
            signs_in(&account.home);
            let changed = std::time::UNIX_EPOCH
                + Duration::from_secs(u64::try_from(word / 1_000).unwrap() + 2);
            fs::File::options()
                .write(true)
                .open(account.home.join(".credentials.json"))
                .unwrap()
                .set_modified(changed)
                .unwrap();
        }
        Change::Contradicted => under_lock(&core, || {
            let changed = core.db().execute(
                "UPDATE accounts SET extra_charge_contradicted = 1 WHERE id = ?1",
                [&account.id],
            );
            assert_eq!(changed.unwrap(), 1);
        }),
        _ => {}
    }
    *vendor.asked_for.lock().unwrap() = Some((reply, change, word + FRESH));
    core.restart();
    let mut page = new_page(&core).await;
    if change == Change::PossibleMeanwhile || reply == Reply::SaysOff {
        wait("the question", || {
            (!vendor.questions.lock().unwrap().is_empty()).then_some(())
        })
        .await;
        if change == Change::PossibleMeanwhile {
            says(&mut page, &account, "possible").await;
        }
        if reply == Reply::SaysOff {
            account.reading_at(&core, 31, now() + HOUR, before_the_stop);
        }
        if change == Change::NoWordThenCharged {
            let charged = json!({"source":"claude_usage", "answer":"possible", "at":word});
            under_lock(&core, || {
                let changed = core.db().execute(
                    "UPDATE accounts SET extra_charge_contradicted = 1, extra_charge_evidence =
                        json_set(COALESCE(extra_charge_evidence, '{}'), '$.program', json(?2))
                     WHERE id = ?1",
                    params![account.id, charged.to_string()],
                );
                assert_eq!(changed.unwrap(), 1);
            });
        }
        assert!(
            lines(&mut page).await.is_empty(),
            "the question was over too soon, so this case has shown nothing"
        );
        vendor.answered.store(true, Ordering::Release);
    }
    let summary = whole_summary(&mut page, 1).await;
    let accounts = page.req("account.list", json!({})).await;
    let shown = ok(&accounts)["accounts"].as_array().unwrap();
    let shown = shown.iter().find(|row| row["id"] == account.id).unwrap();
    let questions = vendor.questions.lock().unwrap().clone();
    println!(
        "ADE1108 {reply:?}, {change:?}, {person}, {numbers:?}: {summary:?}, the account: {shown}"
    );
    // Of a limit known as used up there is nothing to ask.
    if matches!(numbers, Numbers::UsedUp | Numbers::Refused) {
        assert_eq!(questions.len(), 0, "{reply:?}, {change:?}: {questions:?}");
    } else {
        assert_eq!(questions.len(), 1, "{reply:?}, {change:?}: {questions:?}");
    }
    if reply == Reply::SaysOff {
        let last = &shown["extra_charges"]["last_known"];
        assert_eq!(last["overage"], "none", "{shown}");
        assert_ne!(
            last["checked_at"],
            timestamp(word),
            "no new word was kept, so this case has shown nothing: {shown}"
        );
        assert_eq!(shown["limits"]["windows"][0]["used_percent"], 31, "{shown}");
    }
    if change == Change::GrowsOld {
        assert!(
            questions[0] < word + FRESH,
            "the word was old before the question, so this case has shown nothing"
        );
    }
    Opened {
        vendor,
        line: summary[0].clone(),
        account: shown.clone(),
        core,
        terminal,
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.vendor.release_silent.store(true, Ordering::Release);
    }
}

impl Opened {
    fn is_back(&self) {
        assert_eq!(self.line["state"], "continued", "{}", self.line);
        self.core.launches.recv_timeout(BOUND).unwrap();
        assert!(terminal_generation(&self.core, &self.terminal, 2).is_some());
        assert_no_launch(&self.core);
    }

    fn is_down(&self, why: &str) {
        assert_eq!(self.line["state"], "limit_unknown", "{why}: {}", self.line);
        assert!(terminal_generation(&self.core, &self.terminal, 2).is_none());
        assert_no_launch(&self.core);
    }
}

/// Nobody can ask Claude Code for its limits there (accounts.md 4.1).
fn not_run() -> bool {
    let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
    if windows {
        println!("ADE1108 NOT RUN on Windows");
    }
    windows
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_that_nothing_is_charged_outlives_both_silences_of_the_question() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        let opened = opens(reply, Change::Nothing).await;
        opened.is_back();
        // The store has what the failure has left of the word, as for every other start.
        if reply == Reply::EndsAtOnce {
            assert_eq!(opened.account["overage"], "unknown", "{}", opened.account);
            let last = &opened.account["extra_charges"]["last_known"];
            assert_eq!(last["check_failed"], true, "{}", opened.account);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_too_old_at_the_decision_brings_nobody_back() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        for change in [Change::Old, Change::GrowsOld] {
            opens(reply, change).await.is_down("an old word");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_for_another_sign_in_or_version_brings_nobody_back() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        for change in [
            Change::SignInBefore,
            Change::SignInMeanwhile,
            Change::Version,
        ] {
            opens(reply, change)
                .await
                .is_down("a word for something else");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contradicted_word_or_an_unreadable_answer_brings_nobody_back() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        opens(reply, Change::Contradicted)
            .await
            .is_down("a contradicted word");
    }
    opens(Reply::Unreadable, Change::Nothing)
        .await
        .is_down("an unreadable answer is no silence");
}

/// The person's word that it may cost money goes before the vendor's that it does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_who_says_that_it_may_cost_money_is_heard_before_and_during_the_question() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        for change in [Change::PossibleBefore, Change::PossibleMeanwhile] {
            let opened = opens(reply, change).await;
            assert_eq!(opened.account["overage"], "possible", "{}", opened.account);
            opened.is_down("the person says that it may cost money");
        }
    }
}

/// The person has said that nothing extra is charged. That does not stand in for a word of the
/// vendor that no longer counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_no_does_not_stand_in_for_a_word_that_no_longer_counts() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        for change in [Change::GrowsOld, Change::SignInMeanwhile] {
            opens_where(reply, change, "none")
                .await
                .is_down("the person's no stood in for the vendor's word");
        }
    }
    opens_where(Reply::Unreadable, Change::Nothing, "none")
        .await
        .is_down("the person's no stood in for an unreadable answer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_word_of_the_vendor_a_persons_no_counts_as_before() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in SILENT {
        opens_where(reply, Change::NoWord, "none").await.is_back();
    }
}

/// The question brings a new word that nothing is charged, and no new limits, so the stop stands.
/// That word brings the agent back, unless the person says that it may cost money or the vendor has
/// charged on this sign-in before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_word_without_new_limits_passes_neither_the_person_nor_an_earlier_charge() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    opens(Reply::SaysOff, Change::Nothing).await.is_back();
    for change in [Change::PossibleBefore, Change::PossibleMeanwhile] {
        opens(Reply::SaysOff, change)
            .await
            .is_down("the new word passed the person's");
    }
    opens(Reply::SaysOff, Change::Contradicted)
        .await
        .is_down("the new word passed an earlier charge");
}

/// The same where the vendor had said nothing of charges before the question. Its first word counts
/// while it is fresh and nothing speaks against it, and a person's no does not stand in for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_word_without_new_limits_is_held_to_the_same() {
    if not_run() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    opens(Reply::SaysOff, Change::NoWord).await.is_back();
    opens_where(Reply::SaysOff, Change::NoWordThenOld, "none")
        .await
        .is_down("the person's no stood in for a first word that is too old");
    opens(Reply::SaysOff, Change::NoWordThenCharged)
        .await
        .is_down("the first word passed a charge");
}
