//! The automatic choice counts the age of a reading from the time at which the service gave the
//! numbers, not from the time at which the core asked (ADE-721, accounts.md 4.2). Here is also what
//! it makes of an account whose sign-in is not proven.
use super::*;

const MINUTE: i64 = 60_000;

/// The age of the numbers that the client gives, `None` while the service refuses them.
type Age = Arc<Mutex<Option<i64>>>;

/// The core asks at every look. `None` on Windows, where it never asks Claude Code without a
/// session (usage.md 2.2).
fn with_numbers(age: Option<i64>) -> Option<(Core, Age)> {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return None;
    }
    let mut core =
        Core::start_with_config(FakeContainment::Cgroup, "reading_min_interval_ms = 1\n");
    let given = Arc::new(Mutex::new(age));
    let age_ms = given.clone();
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    let reset = now() + 60 * MINUTE;
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let config = || {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                PathBuf::from(home.unwrap())
            };
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let status = json!({"authMethod": "claude.ai", "subscriptionType": "max",
                                        "configDirectory": config()});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["mcp", "serve"] => claude_answers::answer(&ctx),
                ["--safe-mode", ..] => {
                    let Some(age) = *age_ms.lock().unwrap() else {
                        claude_answers::without_numbers(&ctx);
                        return;
                    };
                    let limits = claude_answers::Limits {
                        given: now() - age,
                        five_hour: (20, reset),
                        seven_day: None,
                    };
                    claude_answers::answer_with(&ctx, limits);
                }
                _ => {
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
                        input_bytes: Arc::new(AtomicUsize::new(0)),
                    })
                    .unwrap();
                    while let Ok(event) = ctx.next_event(true, BOUND) {
                        if matches!(event, Event::Eof | Event::Signal(_)) {
                            break;
                        }
                    }
                }
            }
        }),
    );
    Some((core, given))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_of_eight_minutes_is_no_free_room_for_the_automatic_choice() {
    let Some((core, given)) = with_numbers(Some(8 * MINUTE)) else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    for account in [&pair.first, &pair.second] {
        account.reading_at(&core, 20, now() + 60 * MINUTE, now() - 10 * MINUTE);
    }

    let refused = start(&mut owner, &pair.project, "old-numbers").await;
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    let stored = |account: &Account| {
        let service = core.service();
        let handle = service.store_handle().unwrap();
        let row = handle.lock().unwrap().account(&account.id).unwrap();
        row.unwrap().account.limits.unwrap()
    };
    let age = stored(&pair.first).age_ms(now()).unwrap();
    assert!((8 * MINUTE..9 * MINUTE).contains(&age), "{age}");
    assert_no_launch(&core);

    *given.lock().unwrap() = Some(0);
    let started = start(&mut owner, &pair.project, "new-numbers").await;
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}

/// The service refuses the numbers for some minutes after several starts in a row. The client still
/// names the plan, and the reading of three minutes ago shows room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_the_core_goes_by_the_stored_reading_while_the_service_gives_no_numbers() {
    let Some((core, given)) = with_numbers(Some(0)) else {
        return;
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    *given.lock().unwrap() = None;
    let reset = now() + 60 * MINUTE;
    pair.second.reading_at(&core, 20, reset, now() - 3 * MINUTE);
    let (_, launch, _peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    assert_home(&launch, &pair.second);
    assert_no_launch(&core);
}

/// A client that has not answered says nothing of who pays for the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_whose_client_has_not_answered_is_not_told_as_unverified_billing() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Without fresh numbers its gate gives the same reason, and a person reads it once.
    let old = now() - 10 * MINUTE;
    pair.second.reading_at(&core, 20, now() + 60 * MINUTE, old);
    let unknown = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'unknown')";
    assert_eq!(core.db().execute(unknown, []).unwrap(), 2);
    let refused = start(&mut owner, &pair.project, "unanswered").await;
    let candidates = refused["error"]["details"]["candidates"]
        .as_array()
        .unwrap();
    for account in [&pair.first, &pair.second] {
        let mut seen = 0;
        for candidate in candidates {
            if candidate["account_id"] != account.id {
                continue;
            }
            let reasons = candidate["reasons"].as_array().unwrap();
            let count = |reason: &str| reasons.iter().filter(|told| *told == reason).count();
            assert_eq!(count("vendor_limit_unknown"), 1, "{candidate}");
            assert_eq!(count("billing_unverified"), 0, "{candidate}");
            seen += 1;
        }
        assert!(seen > 0, "{refused}");
    }
    assert_no_launch(&core);
}

/// The page tells a lost sign-in from a folder in which nobody is signed in. The choice does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_without_a_sign_in_is_passed_over_in_either_state() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    for (state, key) in [("signed_out", "out"), ("expired", "lost")] {
        let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2";
        let changed = core.db().execute(stored, params![state, pair.first.id]);
        assert_eq!(changed.unwrap(), 1);
        let started = start(&mut owner, &pair.project, key).await;
        assert_account(ok(&started), &pair.second);
        assert_home(&last_launch(&core), &pair.second);
        // Such an account offers no models either. The state itself is a reason of its own.
        let made = keep_model::decisions(&core, ok(&started));
        let considered = made[0]["considered"].as_array().unwrap().iter();
        let mut seen = 0;
        for row in considered.filter(|row| row["account_id"] == pair.first.id) {
            let mut blockers = row["blockers"].as_array().unwrap().iter();
            assert!(blockers.any(|blocker| blocker["reason"] == state), "{row}");
            seen += 1;
        }
        assert!(seen > 0, "{}", made[0]);
    }
}

/// The role goes on with the plan's other account, although its own one shows room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_leaves_an_account_without_a_sign_in_in_either_state() {
    for state in ["signed_out", "expired"] {
        let mut core = Core::start_with_config(
            FakeContainment::Cgroup,
            "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        );
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (project, first) = (&pair.project, &pair.first.id);
        let (started, source) = core
            .launch(&mut owner, project, first, "worker", "worker")
            .await;
        let peer = verified_claude(&core, &started["terminal"], &source, false).await;
        reboot_policy(&mut owner, &started).await;
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        let stored = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1) WHERE id = ?2";
        let changed = core.db().execute(stored, params![state, first]);
        assert_eq!(changed.unwrap(), 1);
        drop(peer);
        core.restart();
        let successor = last_launch(&core);
        assert_resume(&successor, &pair.second, &source);
        let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
        let _proof = verified_claude(&core, &terminal, &successor, true).await;
        let mut owner = core.owner().await;
        wait_recovery(&mut owner, project, &started, "recovered").await;
        assert_no_launch(&core);
    }
}
