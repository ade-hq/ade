//! What a window hears when a Claude Code sign-in helper stays after its input closes.
use super::*;

const MARKER: Stage = Stage::Core("account.client_does_not_end");
const LOOK: Duration = Duration::from_millis(50);

async fn account_is_stalled(owner: &mut Client, account: &Account) -> bool {
    let listed = owner.req("account.list", json!({})).await;
    let row = ok(&listed)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .expect("the account is listed");
    row["check_stalled"] == true
}

async fn heard(window: &mut Client, account: &Account, stalled: bool) {
    let event = async {
        loop {
            let message = window.read().await;
            let row = &message["data"]["account"];
            if message["name"] == "account.updated"
                && row["id"] == account.id
                && (row["check_stalled"] == true) == stalled
            {
                return;
            }
        }
    };
    assert!(
        tokio::time::timeout(BOUND, event).await.is_ok(),
        "the account settings must hear check_stalled={stalled} without reloading"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_check_that_will_not_end_is_reported_only_while_it_is_alive() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let other =
        Account::register(&core, &mut owner, "other", AccountClient::ClaudeCode, false).await;
    let mut window = core.owner().await;
    ok(&window
        .req("events.subscribe", json!({"topics":["accounts"]}))
        .await);

    // Own the release sender in the case so even a failed assertion lets the helper leave.
    let (release, leaves) = mpsc::channel::<()>();
    let leaves = Mutex::new(leaves);
    let (closing_input, input_closed) = mpsc::channel();
    let (leaves_on_signal, signals) = mpsc::channel();
    let home = core.root.path().canonicalize().unwrap().join("stalled");
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
            } else if args == ["mcp", "serve"] {
                ctx.catch_signals();
                claude_answers::request(&ctx);
                let here = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                if here.map(Path::new) != Some(home.as_path()) {
                    return;
                }
                if closing_input.send((ctx.pid(), Instant::now())).is_err() {
                    return;
                }
                let leaves = leaves.lock().unwrap();
                loop {
                    match leaves.try_recv() {
                        Ok(()) | Err(mpsc::TryRecvError::Disconnected) => return,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    if matches!(ctx.next_event(false, LOOK), Ok(Event::Signal(_)) | Err(_)) {
                        let _ = leaves_on_signal.send(());
                        return;
                    }
                }
            } else if claude_answers::asked(&args) {
                claude_answers::answer(&ctx);
            } else if args == ["auth", "status"] || args == ["--safe-mode", "auth", "status"] {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let status =
                    json!({"authMethod":"claude.ai", "configDirectory":home.map(PathBuf::from)});
                ctx.write_out(status.to_string().as_bytes()).unwrap();
            }
        }),
    );

    // This account has no usage question. Its sign-in check introduces the client before
    // asking for status.
    let account = Account::register(
        &core,
        &mut owner,
        "stalled",
        AccountClient::ClaudeCode,
        true,
    )
    .await;
    assert!(!account_is_stalled(&mut owner, &account).await);
    assert!(!account_is_stalled(&mut owner, &other).await);
    // The production renewal hold may last 31 s before the input closes.
    let (pid, closed_at) = input_closed
        .recv_timeout(Duration::from_secs(45))
        .expect("the introduced client's input closes");
    assert!(core.machine.identity_of(pid).is_some());
    assert!(!account_is_stalled(&mut owner, &account).await);

    // Use the same marker as production without shortening its 90 s wait.
    let marked = tokio::time::timeout(Duration::from_secs(105), async {
        loop {
            if core
                .trace
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|event| event.stage == MARKER)
            {
                break;
            }
            tokio::time::sleep(LOOK).await;
        }
    })
    .await;
    assert!(
        marked.is_ok(),
        "the helper reached the existing stall marker"
    );
    println!(
        "the sign-in helper reached the stall marker {:?} after input closed",
        closed_at.elapsed()
    );
    assert!(core.machine.identity_of(pid).is_some());
    assert!(
        signals.try_recv().is_err(),
        "the core must leave the helper alive"
    );
    heard(&mut window, &account, true).await;
    assert!(account_is_stalled(&mut owner, &account).await);
    assert!(!account_is_stalled(&mut owner, &other).await);

    drop(release);
    heard(&mut window, &account, false).await;
    assert!(!account_is_stalled(&mut owner, &account).await);
    assert!(core.machine.identity_of(pid).is_none());
    assert!(signals.try_recv().is_err());

    core.restart();
    let mut owner = core.owner().await;
    assert!(!account_is_stalled(&mut owner, &account).await);
    assert!(!account_is_stalled(&mut owner, &other).await);
}
