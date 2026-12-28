//! Claude Code said shortly before the window opened that nothing is charged past the plan. An
//! agent has stopped at the limit there without a date, and the one question brings no answer.
use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::store_program_no;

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
}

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
}

/// What the client does when it is asked. Until `questions` begins it answers as always.
struct Vendor {
    asked_for: Mutex<Option<(Reply, Change, i64)>>,
    questions: Mutex<Vec<i64>>,
}

impl Vendor {
    fn install(core: &mut Core) -> Arc<Self> {
        let vendor = Arc::new(Self {
            asked_for: Mutex::default(),
            questions: Mutex::default(),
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
                    if claude_answers::request(&ctx).is_none() {
                        return;
                    }
                    state.questions.lock().unwrap().push(now());
                    match change {
                        Change::SignInMeanwhile => signs_in(home.as_ref().unwrap()),
                        Change::Version => fs::write(&program, "another version").unwrap(),
                        _ => {}
                    }
                    match reply {
                        Reply::EndsAtOnce => {
                            while change == Change::GrowsOld && now() <= word_ends {
                                if !matches!(ctx.sleep(Duration::from_millis(10)), Ok(None)) {
                                    return;
                                }
                            }
                            ctx.exit(1);
                        }
                        Reply::Hangs => {
                            while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                                ctx.next_event(true, 2 * BOUND)
                            {}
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
    core: Core,
    terminal: Value,
    line: Value,
    account: Value,
}

async fn opens(reply: Reply, change: Change) -> Opened {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let vendor = Vendor::install(&mut core);
    let mut owner = core.owner().await;
    let project = core.project("team");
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
    let closed = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");

    after(now()).await;
    let word = match change {
        Change::Old => now() - FRESH - 1,
        // The core restarts and asks in this time, and waits for longer than it.
        Change::GrowsOld => now() - FRESH + 4_500,
        _ => now(),
    };
    store_program_no(&core, &account, word);
    match change {
        Change::SignInBefore => {
            after(word).await;
            signs_in(&account.home);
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
    let summary = whole_summary(&mut page, 1).await;
    let accounts = page.req("account.list", json!({})).await;
    let shown = ok(&accounts)["accounts"].as_array().unwrap();
    let shown = shown.iter().find(|row| row["id"] == account.id).unwrap();
    let questions = vendor.questions.lock().unwrap().clone();
    println!("ADE1108 {reply:?}, {change:?}: {summary:?}, the account: {shown}");
    assert_eq!(questions.len(), 1, "{reply:?}, {change:?}: {questions:?}");
    if change == Change::GrowsOld {
        assert!(
            questions[0] < word + FRESH,
            "the word was old before the question, so this case has shown nothing"
        );
    }
    Opened {
        line: summary[0].clone(),
        account: shown.clone(),
        core,
        terminal,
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
