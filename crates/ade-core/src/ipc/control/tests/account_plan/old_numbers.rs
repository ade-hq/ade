//! The automatic choice counts the age of a reading from the time at which the service gave the
//! numbers, not from the time at which the core asked (ADE-721, accounts.md 4.2).
use super::*;

const MINUTE: i64 = 60_000;

/// The age of the numbers that the client gives, `None` while the service refuses them.
type Age = Arc<Mutex<Option<i64>>>;

/// The core asks at every look. `None` on Windows, where it never asks Claude Code without a
/// session (usage.md 2.2).
fn with_numbers(age: Option<i64>) -> Option<(Core, Age)> {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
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
    *given.lock().unwrap() = None;
    let reset = now() + 60 * MINUTE;
    pair.second.reading_at(&core, 20, reset, now() - 3 * MINUTE);
    let (_, launch, _peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    assert_home(&launch, &pair.second);
    assert_no_launch(&core);
}
