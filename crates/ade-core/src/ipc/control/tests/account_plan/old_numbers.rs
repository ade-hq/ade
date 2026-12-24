//! The automatic choice counts the age of a reading from the time at which the service gave the
//! numbers, not from the time at which the core asked (ADE-721, accounts.md 4.2).
use super::*;

const MINUTE: i64 = 60_000;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_of_eight_minutes_is_no_free_room_for_the_automatic_choice() {
    // Without a session the core never asks Claude Code on Windows (usage.md 2.2).
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let mut core =
        Core::start_with_config(FakeContainment::Cgroup, "reading_min_interval_ms = 1\n");
    // The core asks the client for its version in the person's home, which this machine lacks.
    fs::create_dir_all(core.service().platform.paths.home()).unwrap();
    let age_ms = Arc::new(Mutex::new(8 * MINUTE));
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    let age = age_ms.clone();
    let reset = timestamp(now() + 60 * MINUTE);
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
                    let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                    let limits = json!({"five_hour": {"utilization": 20, "resets_at": reset}});
                    let given = now() - *age.lock().unwrap();
                    let kept = json!({"fetchedAtMs": given, "utilization": limits});
                    fs::write(
                        config().join(".claude.json"),
                        json!({"cachedUsageUtilization": kept}).to_string(),
                    )
                    .unwrap();
                    let answer = json!({"type": "control_response", "response": {
                        "subtype": "success", "request_id": request["request_id"], "response": {
                            "session": {"total_cost_usd": 0, "total_api_duration_ms": 0,
                                        "model_usage": {}},
                            "subscription_type": "max", "rate_limits_available": true,
                            "rate_limits": limits,
                        },
                    }});
                    ctx.write_out(format!("{answer}\n").as_bytes()).unwrap();
                }
                _ => {
                    let session = args
                        .windows(2)
                        .find(|arg| arg[0] == "--session-id")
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

    *age_ms.lock().unwrap() = 0;
    let started = start(&mut owner, &pair.project, "new-numbers").await;
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}
