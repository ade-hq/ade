//! A role that stands at its limit: its account is read beside the live session, and a reading
//! newer than the reset is the proof (docs/contracts/recovery.md, a role that stands at its limit).
use super::*;

const PROVED: &str = "recovery.limit_reset_proved";
const STANDS: &str = "recovery.stands_after_reset";
const MINUTE: i64 = 60_000;

/// What the vendor answers to a reading without a turn, and how often it was asked.
#[derive(Default)]
struct Vendor {
    five_hour: Mutex<Option<(u8, i64)>>,
    asked: AtomicUsize,
}

impl Vendor {
    fn says(&self, used: u8, resets_at: i64) {
        *self.five_hour.lock().unwrap() = Some((used, resets_at));
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

/// The fixture's Claude, which also answers readings. Without figures its answer is unreadable.
fn with_readings(core: &mut Core) -> Arc<Vendor> {
    let vendor = Arc::new(Vendor::default());
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    let double = vendor.clone();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.318 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let status = json!({"authMethod": "claude.ai", "subscriptionType": "pro",
                                        "configDirectory": home.map(PathBuf::from)});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["--safe-mode", ..] => {
                    let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                    assert_eq!(request["request"]["subtype"], "get_usage");
                    double.asked.fetch_add(1, Ordering::SeqCst);
                    let Some((used, reset)) = *double.five_hour.lock().unwrap() else {
                        ctx.write_out(b"unreadable\n").unwrap();
                        return;
                    };
                    let answer = json!({"type": "control_response", "response": {
                        "subtype": "success", "request_id": request["request_id"], "response": {
                            "session": {"total_cost_usd": 0, "total_api_duration_ms": 0,
                                        "model_usage": {}},
                            "subscription_type": "pro", "rate_limits_available": true,
                            "rate_limits": {"five_hour": {
                                "utilization": used, "resets_at": timestamp(reset),
                            }},
                        },
                    }});
                    ctx.write_out(format!("{answer}\n").as_bytes()).unwrap();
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
                        input_bytes: Default::default(),
                    })
                    .unwrap();
                    while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }
        }),
    );
    vendor
}

struct Role {
    id: Value,
    terminal: Value,
    launch: Launch,
    peer: Client,
}

impl Role {
    /// A verified session whose turn has just been cut by its limit.
    async fn limited(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Self {
        let (started, launch) = core
            .launch(owner, &pair.project, &pair.first.id, key, "worker")
            .await;
        let terminal = started["terminal"].clone();
        let peer = verified_claude(core, &terminal, &launch, false).await;
        let mut role = Self {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        role.reports("UserPromptSubmit", json!({"prompt": "Fix the build"}))
            .await;
        role.reports("StopFailure", json!({"error": "rate_limit"}))
            .await;
        wait("the limit", || {
            (role.state(core) == "at_limit").then_some(())
        })
        .await;
        role
    }

    async fn reports(&mut self, event: &str, mut payload: Value) {
        payload["hook_event_name"] = json!(event);
        payload["session_id"] = json!(self.launch.session);
        hook(&mut self.peer, &self.terminal, event, payload).await;
    }

    fn state(&self, core: &Core) -> Value {
        adapter(core, &self.terminal).unwrap()["binding"]["state"].clone()
    }
}

/// Moves the stored times instead of waiting: the roles came to the limit two hours ago, and it
/// was read then.
fn two_hours_ago(core: &Core, pair: &Pair, roles: &[&Role], reset: i64) {
    let db = core.db();
    for role in roles {
        let moved = db
            .execute(
                "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.binding.state_since', ?2)
                 WHERE terminal_id = ?1",
                params![
                    role.terminal["id"].as_str(),
                    timestamp(now() - 120 * MINUTE)
                ],
            )
            .unwrap();
        assert_eq!(moved, 1);
    }
    five_hour(core, &pair.first, (100, reset), now() - 110 * MINUTE);
}

fn five_hour(core: &Core, account: &Account, (used, reset): (u8, i64), read_at: i64) {
    account.reading(core, used, reset);
    core.db()
        .execute(
            "UPDATE account_readings
             SET read_at = ?2, reading = json_set(reading, '$.read_at', ?3) WHERE account_id = ?1",
            params![account.id, read_at, timestamp(read_at)],
        )
        .unwrap();
}

fn stored(core: &Core, account: &Account) -> Value {
    let reading: String = core
        .db()
        .query_row(
            "SELECT reading FROM account_readings WHERE account_id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&reading).unwrap()
}

fn traced(core: &Core, stage: &'static str) -> usize {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter(|event| event.stage == Stage::Core(stage))
        .count()
}

/// The core looks once a second.
async fn two_looks() {
    tokio::time::sleep(Duration::from_millis(2500)).await;
}

async fn fixture() -> (Core, Arc<Vendor>, Client, Pair) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Without automatic moves, so the roles stay where they stand.
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    (core, vendor, owner, pair)
}

fn has_a_probe() -> bool {
    ade_platform::host_os() != ade_platform::HostOs::Windows
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let watched = Role::limited(&core, &mut owner, &pair, "watched").await;
    let plain = Role::limited(&core, &mut owner, &pair, "plain").await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({"role_id": watched.id, "on_reboot": false, "on_reset": true,
                   "on_crash": false, "authority": "ade", "expect_revision": 0}),
        )
        .await);
    vendor.says(2, now() + 300 * MINUTE);
    // Late enough that the core has seen both roles at their limit.
    two_hours_ago(&core, &pair, &[&watched, &plain], now() + 3000);
    let before = stored(&core, &pair.first);
    if !has_a_probe() {
        two_looks().await;
        two_looks().await;
        assert_eq!((vendor.asked(), traced(&core, PROVED)), (0, 0));
        assert_eq!(stored(&core, &pair.first), before);
        return;
    }
    wait("the proof for both roles", || {
        (traced(&core, PROVED) == 2).then_some(())
    })
    .await;
    assert_eq!(vendor.asked(), 1, "one reading serves the account");
    assert_eq!(stored(&core, &pair.first)["verdict"], "room");
    for role in [&watched, &plain] {
        assert_eq!(role.state(&core), "at_limit");
    }
    // The agents still have their minute, and nothing was started for them.
    assert_eq!(traced(&core, STANDS), 0);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_figures_and_a_failed_reading_prove_nothing_and_the_last_reading_stays() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let reset = now() - 30 * MINUTE;
    two_hours_ago(&core, &pair, &[&role], reset);
    let before = stored(&core, &pair.first);
    wait("the failed reading", || (vendor.asked() == 1).then_some(())).await;
    two_looks().await;
    assert_eq!(stored(&core, &pair.first), before);

    // Read anew, with the same window as before the reset.
    for used in [100, 40] {
        five_hour(&core, &pair.first, (used, reset), now());
        two_looks().await;
        assert_eq!(traced(&core, PROVED), 0, "{used}%");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_goes_on_within_the_minute_does_not_stand() {
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut goes_on = Role::limited(&core, &mut owner, &pair, "goes-on").await;
    let stays = Role::limited(&core, &mut owner, &pair, "stays").await;
    let reset = now() - 30 * MINUTE;
    two_hours_ago(&core, &pair, &[&goes_on, &stays], reset);
    wait("both roles to be asked for", || {
        (vendor.asked() >= 1).then_some(())
    })
    .await;
    two_looks().await;
    let after = (2, now() + 300 * MINUTE);
    five_hour(&core, &pair.first, after, now() - MINUTE + 6000);
    wait("the proof for both roles", || {
        (traced(&core, PROVED) == 2).then_some(())
    })
    .await;
    assert_eq!(traced(&core, STANDS), 0);
    let fired = json!({"notification_type": "quota_auto_resume_fired"});
    goes_on.reports("Notification", fired).await;
    wait("the role to go on", || {
        (goes_on.state(&core) == "running").then_some(())
    })
    .await;
    wait("the second look", || {
        (traced(&core, STANDS) > 0).then_some(())
    })
    .await;
    two_looks().await;
    assert_eq!(traced(&core, STANDS), 1);
}
