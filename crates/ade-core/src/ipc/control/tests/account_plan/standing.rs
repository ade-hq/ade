//! A role that stands at its limit: its account is read beside the live session, and a reading
//! newer than the reset is the proof (docs/contracts/recovery.md, a role that stands at its limit).
use super::{
    holds::{assert_held, hold, lift, store, write_hold},
    *,
};

mod beside;
mod brought_back;
mod charge_recovery;
mod display_block;
mod extra_usage;
mod failback;
mod goes_on;
mod limit_move;
mod missing_package;
mod model_list;
mod refused_look;
mod restart;
mod resumed;
mod stop_beside;
mod stopped_work;
mod undated_stop;
mod went_on;

const PROVED: &str = "recovery.limit_reset_proved";
const STANDS: &str = "recovery.stands_after_reset";
const MINUTE: i64 = 60_000;
const USAGE_QUESTION: &str = "test.claude_get_usage";

/// What the vendor answers to a reading without a turn, and how often it was asked.
#[derive(Default)]
pub(super) struct Vendor {
    /// Accounts for which a case replays the full captured reply with the charge switch set.
    extra_usage: Mutex<HashMap<PathBuf, bool>>,
    charge_reading_age: std::sync::atomic::AtomicI64,
    charge_windows: Mutex<Option<(u64, i64)>>,
    five_hour: Mutex<Option<(u8, i64)>>,
    given_at: Mutex<Option<i64>>,
    /// The folder of each question.
    asked: Mutex<Vec<PathBuf>>,
    /// Exit without a reply for this account alone.
    pub(super) unanswered: Mutex<Option<PathBuf>>,
    /// It is asked and says nothing until this ends.
    silent: AtomicBool,
    /// The quota command attempts a model call instead of answering.
    model_call: AtomicBool,
    /// The weekly window, without which it gives the other one alone.
    seven_day: Mutex<Option<(u64, i64)>>,
    /// The client keeps no time of its numbers.
    undated: AtomicBool,
    /// The client stays after its answer until its input is closed, as the real one does.
    stays: AtomicBool,
    /// How often a client that stayed was given a second line.
    listed: AtomicUsize,
    /// A fixture can crash its client by writing the exit command.
    crash_on_exit: AtomicBool,
    /// The client has been updated since the accounts were added.
    updated: AtomicBool,
    /// Who the client says is signed in. Without it, the plan.
    method: Mutex<Option<&'static str>>,
    /// What the question about the limits with this number meets.
    then: Mutex<Option<(usize, Then)>>,
    /// How many questions about the limits each question of who is signed in came after.
    status_after: Mutex<Vec<usize>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Then {
    /// No answer until the case takes this back.
    Silent,
    /// Nobody is signed in there any more.
    Nobody,
}

impl Vendor {
    pub(super) fn says(&self, used: u8, resets_at: i64) {
        self.says_at(used, resets_at, None);
    }

    pub(super) fn says_at(&self, used: u8, resets_at: i64, given_at: Option<i64>) {
        *self.given_at.lock().unwrap() = given_at;
        *self.five_hour.lock().unwrap() = Some((used, resets_at));
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    /// One more question about the limits: in which folder, and which one it is.
    fn asks(&self, ctx: &ProcCtx) -> (PathBuf, usize) {
        let folder = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
        let folder = folder.map(PathBuf::from).unwrap_or_default();
        let mut asked = self.asked.lock().unwrap();
        asked.push(folder.clone());
        (folder, asked.len())
    }

    /// How often the client of this account was asked.
    pub(super) fn asked_of(&self, account: &Account) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|one| **one == account.home).count()
    }
}

/// A client whose saved sign-in has expired.
const EXPIRED: &str = "expired";

/// The fixture's Claude, which also answers readings. Without figures its answer is unreadable.
fn with_readings(core: &mut Core) -> Arc<Vendor> {
    // A reading asks the client for its version in the person's home, which this machine lacks.
    fs::create_dir_all(core.service().platform.paths.home()).unwrap();
    let vendor = Arc::new(Vendor::default());
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    let double = vendor.clone();
    let registrations = claude_answers::Registrations::default();
    let trace = core.service().platform.trace.clone();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] if double.updated.load(Ordering::SeqCst) => {
                    ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
                }
                ["--version"] => ctx.write_out(b"2.1.318 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    registrations.status(&ctx);
                    let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let asked = double.asked.lock().unwrap().len();
                    double.status_after.lock().unwrap().push(asked);
                    let method = double.method.lock().unwrap().unwrap_or("claude.ai");
                    if method == "silent" {
                        return;
                    }
                    if method == NOBODY {
                        let status = json!({"authMethod": "none",
                                            "configDirectory": home.map(PathBuf::from)});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                        ctx.exit(1);
                        return;
                    }
                    let mut status = json!({"authMethod": method, "subscriptionType": "pro",
                                            "configDirectory": home.map(PathBuf::from)});
                    add_claude_organization(&mut status, home.map(Path::new));
                    if method == EXPIRED {
                        status["authMethod"] = json!("claude.ai");
                        status["loginExpiresAt"] = json!(now() - 60_000);
                    }
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["mcp", "serve"] => claude_answers::answer(&ctx),
                ["--safe-mode", ..] if registrations.open(&ctx) => claude_answers::answer(&ctx),
                ["--safe-mode", ..] if *double.method.lock().unwrap() == Some(NOBODY) => {
                    double.asks(&ctx);
                    claude_answers::nobody(&ctx);
                }
                ["--safe-mode", ..] if *double.method.lock().unwrap() == Some(EXPIRED) => {
                    let Some(request) = claude_answers::request(&ctx) else {
                        return;
                    };
                    double.asks(&ctx);
                    // It has a saved sign-in, and the service does not take it any more.
                    let nobody = claude_answers::nobody_line();
                    let mut refused: Value = serde_json::from_str(&nobody).unwrap();
                    refused["response"]["response"]["rate_limits_available"] = json!(true);
                    claude_answers::reply(&ctx, &request, refused);
                }
                ["--safe-mode", ..] => {
                    let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                    assert_eq!(request["request"]["subtype"], "get_usage");
                    let folder = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let folder = folder.map(PathBuf::from).unwrap_or_default();
                    let number = {
                        let mut asked = double.asked.lock().unwrap();
                        let label = folder.file_name().and_then(OsStr::to_str).unwrap_or("");
                        trace.emit(label, None, Stage::Core(USAGE_QUESTION));
                        asked.push(folder.clone());
                        asked.len()
                    };
                    if double.unanswered.lock().unwrap().as_ref() == Some(&folder) {
                        return;
                    }
                    let meets = |then| *double.then.lock().unwrap() == Some((number, then));
                    if meets(Then::Nobody) {
                        *double.method.lock().unwrap() = Some(NOBODY);
                        let nobody = serde_json::from_str(&claude_answers::nobody_line());
                        claude_answers::reply(&ctx, &request, nobody.unwrap());
                        return;
                    }
                    while double.silent.load(Ordering::SeqCst) || meets(Then::Silent) {
                        if !matches!(ctx.sleep(Duration::from_millis(20)), Ok(None)) {
                            return;
                        }
                    }
                    if double.model_call.load(Ordering::SeqCst) {
                        ctx.write_out(b"{\"type\":\"system\",\"subtype\":\"api_retry\"}\n")
                            .unwrap();
                        return;
                    }
                    let charges = double.extra_usage.lock().unwrap().get(&folder).copied();
                    if let Some(enabled) = charges {
                        let age = double.charge_reading_age.load(Ordering::SeqCst);
                        let mut limits = claude_answers::Limits::recorded(now() - age);
                        if let Some(window) = *double.charge_windows.lock().unwrap() {
                            limits.five_hour = window;
                        }
                        let (reply, kept) =
                            super::extra_usage::recorded_claude_reply(limits, json!(enabled));
                        claude_answers::keep(&ctx, kept);
                        claude_answers::reply(&ctx, &request, reply);
                        return;
                    }
                    let Some((used, reset)) = *double.five_hour.lock().unwrap() else {
                        ctx.write_out(b"unreadable\n").unwrap();
                        return;
                    };
                    let limits = claude_answers::Limits {
                        given: double.given_at.lock().unwrap().unwrap_or_else(now),
                        five_hour: (used.into(), reset),
                        seven_day: None,
                    };
                    let limits = claude_answers::Limits {
                        seven_day: *double.seven_day.lock().unwrap(),
                        ..limits
                    };
                    if double.undated.load(Ordering::SeqCst) {
                        claude_answers::reply(&ctx, &request, limits.told().0);
                        return;
                    }
                    claude_answers::answer_to(&ctx, &request, limits);
                    while double.stays.load(Ordering::SeqCst) {
                        match ctx.next_event(true, BOUND) {
                            Ok(Event::Input(_)) => {
                                double.listed.fetch_add(1, Ordering::SeqCst);
                            }
                            Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                            Ok(Event::Tick | Event::Resize(_)) => {}
                        }
                    }
                }
                _ => {
                    let session = args
                        .windows(2)
                        .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                        .unwrap()[1]
                        .clone();
                    let input_bytes = Arc::new(AtomicUsize::new(0));
                    send.send(Launch {
                        pid: ctx.pid(),
                        env: ctx.environment().clone(),
                        session,
                        args,
                        input_bytes: input_bytes.clone(),
                    })
                    .unwrap();
                    while let Ok(event) = ctx.next_event(true, BOUND) {
                        match event {
                            Event::Input(bytes) => {
                                if double.crash_on_exit.load(Ordering::SeqCst)
                                    && bytes.trim_ascii() == b"exit"
                                {
                                    ctx.exit(1);
                                    return;
                                }
                                input_bytes.fetch_add(bytes.len(), Ordering::Relaxed);
                            }
                            Event::Tick | Event::Resize(_) => {}
                            Event::Eof | Event::Signal(_) => break,
                        }
                    }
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
        Self::reaches_its_limit(core, &started, launch).await
    }

    /// Two of them. Both start before the first one comes to its limit: after that the core asks the
    /// person at a start on the account.
    async fn two_limited(
        core: &Core,
        owner: &mut Client,
        pair: &Pair,
        keys: [&str; 2],
    ) -> (Self, Self) {
        let (project, account) = (&pair.project, &pair.first.id);
        let (first, first_launch) = core
            .launch(owner, project, account, keys[0], "worker")
            .await;
        let (second, second_launch) = core
            .launch(owner, project, account, keys[1], "worker")
            .await;
        (
            Self::reaches_its_limit(core, &first, first_launch).await,
            Self::reaches_its_limit(core, &second, second_launch).await,
        )
    }

    async fn reaches_its_limit(core: &Core, started: &Value, launch: Launch) -> Self {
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
    under_lock(core, || {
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
        pair.first
            .reading_at(core, 100, reset, now() - 110 * MINUTE);
    });
}

/// One write: a pass that saw the reading as taken just now would not ask the vendor beside it,
/// and would ask again only a minute later.
fn five_hour(core: &Core, account: &Account, (used, reset): (u8, i64), read_at: i64) {
    under_lock(core, || account.reading_at(core, used, reset, read_at));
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

/// Two more passes over the standing roles. The second began after this call, so it has seen
/// whatever the case wrote before.
async fn two_looks(core: &Core) {
    let service = core.service();
    let seen = service.pty.limit_looks();
    wait("two looks at the standing roles", || {
        (service.pty.limit_looks() >= seen + 2).then_some(())
    })
    .await;
}

/// The reset the core waits for with this role, and whether the role stands after it.
fn awaited(core: &Core, role: &Role) -> Option<(i64, bool)> {
    let terminal = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    let reset = core.service().pty.asked(terminal, generation).reset?;
    Some((reset.at, reset.stands))
}

/// Not one byte was typed into the agent.
fn untyped(role: &Role) {
    assert_eq!(role.launch.input_bytes.load(Ordering::Relaxed), 0);
}

/// A core that looks at the standing roles twenty times a second instead of once. What a look
/// decides is the same: it is counted when it is over.
///
/// Not for a case that waits for something no look counts, such as the tab's own look once a second
/// or the time a confirmation takes: there it ends before a mistake shows.
fn looks_often(config: &str) -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("recovery_tick_ms = 50\n{config}"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

async fn fixture() -> (Core, Arc<Vendor>, Client, Pair) {
    with_pair(looks_often("")).await
}

pub(super) async fn with_pair(mut core: Core) -> (Core, Arc<Vendor>, Client, Pair) {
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

fn require_probe() -> bool {
    let available = has_a_probe();
    if !available {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
    }
    available
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sending_a_dialogue_message_at_an_undated_limit_asks_for_room() {
    if !require_probe() {
        println!("Claude Code quota probing is unavailable on this platform");
        return;
    }
    let (core, vendor, mut owner, pair) = with_pair(Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    ))
    .await;
    let dialogue = Dialogue::install(&core)
        .await
        .expect("managed Claude fixture");
    let started = ok(&owner
        .mutation(
            "agent.start",
            json!({
                "project_id": pair.project, "client": "claude_code", "managed": true,
                "account_id": pair.first.id,
                "role": {"key": "worker", "title": "Worker"}, "cwd": {"kind": "project"},
                "control": {"set": "worker"},
            }),
            Uuid::now_v7(),
        )
        .await)
    .clone();
    let launch = dialogue.launch();
    assert_home(&launch, &pair.first);
    let role = Role::reaches_its_limit(&core, &started, launch).await;
    dialogue.deaf.store(true, Ordering::SeqCst);
    let terminal = role.terminal["id"].as_str().unwrap();
    let shared = core.service().store_handle().unwrap();
    let since = shared
        .lock()
        .unwrap()
        .undated_limit(terminal, 1)
        .unwrap()
        .unwrap()
        .1
        .since;
    let reset = now() + 300 * MINUTE;
    vendor.says(2, reset);
    *vendor.seven_day.lock().unwrap() = Some((5, reset + 6 * 24 * 60 * MINUTE));
    let before = vendor.asked_of(&pair.first);
    let call = |action| json!({"terminal_id": terminal, "expect_generation": 1, "action": action});
    ok(&owner
        .req("dialogue.turn", call(json!({"kind":"status"})))
        .await);
    assert_eq!(
        vendor.asked_of(&pair.first),
        before,
        "reading the dialogue asks nothing"
    );
    let action = call(
        json!({"kind":"submit", "id":"8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f",
                            "text":"Continue the work"}),
    );
    ok(&owner.req("dialogue.turn", action.clone()).await);
    wait(
        "the dialogue message asks and saves quota for live Claude",
        || {
            let store = shared.lock().unwrap();
            let asked_at = store.limits_asked_at(&pair.first.id).unwrap()?;
            (vendor.asked_of(&pair.first) == before + 1
                && asked_at > since
                && store.undated_limit(terminal, 1).unwrap().is_none())
            .then_some(())
        },
    )
    .await;
    ok(&owner.req("dialogue.turn", action).await);
    assert_eq!(vendor.asked_of(&pair.first), before + 1);
    assert!(dialogue.launches.lock().unwrap().try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let (watched, plain) = Role::two_limited(&core, &mut owner, &pair, ["watched", "plain"]).await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({"role_id": watched.id, "on_reboot": false, "on_reset": true,
                   "on_crash": false, "authority": "ade", "expect_revision": 0}),
        )
        .await);
    // The looks that found the roles at their limit are over: none of them asks after this.
    two_looks(&core).await;
    // Without an answer each role asks for itself, and leaves the vendor alone for a minute.
    two_hours_ago(&core, &pair, &[&watched, &plain], now() - 30 * MINUTE);
    two_looks(&core).await;
    let asked = if has_a_probe() { 2 } else { 0 };
    assert_eq!(vendor.asked(), asked, "each role asks once");
    two_looks(&core).await;
    assert_eq!(vendor.asked(), asked, "asked again at the next look");

    // Late enough that the core has seen both roles at their limit.
    let reset = now() + 3000;
    two_hours_ago(&core, &pair, &[&watched, &plain], reset);
    // The vendor answers only once the core awaits this reset with both roles.
    for role in [&watched, &plain] {
        wait("the limit to be seen", || {
            (awaited(&core, role) == Some((reset, false))).then_some(())
        })
        .await;
    }
    vendor.says(2, now() + 300 * MINUTE);
    let before = stored(&core, &pair.first);
    if !has_a_probe() {
        two_looks(&core).await;
        two_looks(&core).await;
        assert_eq!((vendor.asked(), traced(&core, PROVED)), (0, 0));
        assert_eq!(stored(&core, &pair.first), before);
        return;
    }
    wait("the proof for both roles", || {
        (traced(&core, PROVED) == 2).then_some(())
    })
    .await;
    assert_eq!(vendor.asked(), asked + 1, "one reading serves the account");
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
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let reset = now() - 30 * MINUTE;
    two_hours_ago(&core, &pair, &[&role], reset);
    let before = stored(&core, &pair.first);
    wait("the failed reading", || (vendor.asked() >= 1).then_some(())).await;
    two_looks(&core).await;
    assert_eq!(stored(&core, &pair.first), before);

    // Read anew, with the same window as before the reset.
    for used in [100, 40] {
        five_hour(&core, &pair.first, (used, reset), now());
        two_looks(&core).await;
        assert_eq!(awaited(&core, &role), Some((reset, false)), "{used}%");
        assert_eq!(traced(&core, PROVED), 0, "{used}%");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_goes_on_within_the_minute_does_not_stand() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let (mut goes_on, stays) =
        Role::two_limited(&core, &mut owner, &pair, ["goes-on", "stays"]).await;
    let reset = now() - 30 * MINUTE;
    two_hours_ago(&core, &pair, &[&goes_on, &stays], reset);
    wait("both roles to be asked for", || {
        (vendor.asked() >= 1).then_some(())
    })
    .await;
    two_looks(&core).await;
    let after = (2, now() + 300 * MINUTE);
    five_hour(&core, &pair.first, after, now());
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
    two_looks(&core).await;
    assert_eq!(traced(&core, STANDS), 0, "the minute is not over");
    core.service().pty.age_reset_proofs(MINUTE);
    wait("the second look", || {
        (traced(&core, STANDS) > 0).then_some(())
    })
    .await;
    two_looks(&core).await;
    assert_eq!(traced(&core, STANDS), 1);
    assert_eq!(awaited(&core, &stays), Some((reset, true)));
    assert_eq!(awaited(&core, &goes_on), None);
}

/// Claude Code in adehq's dialogue: what it was told, and whether it answers.
struct Dialogue {
    told: Mutex<Vec<Value>>,
    deaf: AtomicBool,
    /// While this is set, each message waits for what the client then says of the limits, and is
    /// refused.
    refusals: Mutex<Option<mpsc::Receiver<Value>>>,
    /// Lets a case wait for the work inside the next turn before the client returns its result.
    finish: Mutex<Option<mpsc::Receiver<()>>>,
    started: mpsc::Sender<Launch>,
    launches: Mutex<mpsc::Receiver<Launch>>,
}

impl Dialogue {
    async fn install(core: &Core) -> Option<Arc<Self>> {
        let (program, version) = super::team_dialogue::dialogue_package(core).await?;
        let (started, launches) = mpsc::channel();
        let dialogue = Arc::new(Self {
            told: Mutex::default(),
            deaf: AtomicBool::new(false),
            refusals: Mutex::default(),
            finish: Mutex::default(),
            started,
            launches: Mutex::new(launches),
        });
        dialogue.runs_from(core, program, version);
        Some(dialogue)
    }

    /// Claude Code of this version at this path is this one.
    fn runs_from(self: &Arc<Self>, core: &Core, program: PathBuf, version: &'static str) {
        let double = self.clone();
        core.machine.register_program(
            program,
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                        .unwrap();
                    return;
                }
                let session = args
                    .windows(2)
                    .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                let launch = Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session: session.clone(),
                    args,
                    input_bytes: Default::default(),
                };
                double.started.send(launch).unwrap();
                double.answer(&ctx, &session);
            }),
        );
    }

    fn answer(&self, ctx: &ProcCtx, session: &str) {
        let write = |frame: Value| {
            let _ = ctx.write_out(format!("{frame}\n").as_bytes());
        };
        let mut buffer = Vec::new();
        loop {
            match ctx.next_event(true, BOUND) {
                Ok(Event::Input(bytes)) => buffer.extend(bytes),
                Ok(Event::Tick | Event::Resize(_)) => {}
                _ => return,
            }
            while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<_> = buffer.drain(..=end).collect();
                let frame: Value = serde_json::from_slice(&line).unwrap();
                if frame["type"] == "control_request" {
                    write(json!({"type": "control_response", "response": {
                        "subtype": "success", "request_id": frame["request_id"], "response": {},
                    }}));
                } else if frame["type"] == "user" {
                    let turn = frame["uuid"].clone();
                    self.told.lock().unwrap().push(frame);
                    if let Some(refusals) = &*self.refusals.lock().unwrap() {
                        let Ok(info) = refusals.recv_timeout(BOUND) else {
                            return;
                        };
                        write(json!({"type": "rate_limit_event", "session_id": session,
                                     "rate_limit_info": info}));
                        write(json!({"type": "user", "uuid": turn, "session_id": session,
                                     "isReplay": true}));
                        write(
                            json!({"type": "result", "subtype": "success", "is_error": true,
                                     "api_error": "usage_limit_reached",
                                     "session_id": session, "user_message_uuid": turn}),
                        );
                    } else if !self.deaf.load(Ordering::SeqCst) {
                        write(json!({"type": "user", "uuid": turn, "session_id": session,
                                     "isReplay": true}));
                        if self
                            .finish
                            .lock()
                            .unwrap()
                            .take()
                            .is_some_and(|finish| finish.recv_timeout(BOUND).is_err())
                        {
                            return;
                        }
                        write(json!({"type": "result", "subtype": "success",
                                     "session_id": session, "user_message_uuid": turn}));
                    }
                }
            }
        }
    }

    fn told(&self) -> usize {
        self.told.lock().unwrap().len()
    }

    fn launch(&self) -> Launch {
        let launches = self.launches.lock().unwrap();
        launches.recv_timeout(BOUND).expect("the dialogue started")
    }

    async fn limited(&self, core: &Core, owner: &mut Client, pair: &Pair) -> Role {
        let args = json!({
            "project_id": pair.project, "client": "claude_code", "managed": true,
            "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
            "control": {"set": "worker"},
        });
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let launch = self.launch();
        Role::reaches_its_limit(core, ok(&response), launch).await
    }
}

async fn stopped_dialogue_worker(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
) -> (Value, Value, Launch) {
    let created = owner
        .mutation(
            "task.create",
            json!({
                "project_id":pair.project,"kind":"research","title":"Check the count",
            }),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"]["id"];
    let started = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project,"client":"claude_code","managed":true,
                "account_id":pair.first.id,"role":{"key":"worker","title":"Worker"},
                "cwd":{"kind":"project"},"control":{"set":"worker"},
                "task":{"task_id":task,"purpose":"work","note":"Count the rows"},
            }),
            Uuid::now_v7(),
        )
        .await;
    let worker = ok(&started);
    let terminal = &worker["terminal"];
    let source = dialogue.launch();
    let mut peer = verified_claude(core, terminal, &source, false).await;
    let first = wait("the first assignment", || {
        dialogue.told.lock().unwrap().first().cloned()
    })
    .await;
    hook(&mut peer, terminal, "UserPromptSubmit", json!({
        "hook_event_name":"UserPromptSubmit","session_id":source.session,"prompt":first["message"]["content"],
    })).await;
    let (mut client, _) = core.capability(&source).await;
    ok(&client
        .mutation(
            "task.return",
            json!({
                "task_id":task,"result":"ready","summary":"Ready","report":"First count",
            }),
            Uuid::now_v7(),
        )
        .await);
    hook(
        &mut peer,
        terminal,
        "Stop",
        json!({
            "hook_event_name":"Stop","session_id":source.session,"background_tasks":[],
        }),
    )
    .await;
    report_idle(&mut peer, terminal, &source).await;
    let ended = owner.req("terminal.wait", json!({
        "watch":[{"terminal_id":terminal["id"],"generation":1}],"until":["ended"],"wait_ms":5000,
    })).await;
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    assert_eq!(dialogue.told(), 1);
    (worker.clone(), task.clone(), source)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_dialogue_worker_gets_one_user_frame_for_the_queued_task() {
    use crate::agents::managed::{Queue, queue_path};
    use crate::wire::agents::ManagedTurnState;

    const BRIEF: &str = "Count the rows again using the appendix";
    let (core, vendor, mut owner, pair) = fixture().await;
    let dialogue = Dialogue::install(&core).await;
    assert!(dialogue.is_some() || ade_platform::host_os() != ade_platform::HostOs::Linux);
    let Some(dialogue) = dialogue else {
        return;
    };
    vendor.says(20, now() + 60 * MINUTE);
    let (worker, task, source) = stopped_dialogue_worker(&core, &mut owner, &pair, &dialogue).await;
    let role = &worker["role"]["id"];
    let terminal = &worker["terminal"];
    let sent = owner.mutation("mail.send", json!({
        "project_id":pair.project,"to":{"kind":"role","role_id":role},"text":"Check the dates too.",
    }), Uuid::now_v7()).await;
    let note = &ok(&sent)["message"];
    assert_eq!(note["delivery"]["state"], "queued");

    // Keep this turn open for the inbox read. The stand-in keeps reading after the result.
    let (finish, ends) = mpsc::channel();
    *dialogue.finish.lock().unwrap() = Some(ends);
    let dispatched = owner
        .mutation(
            "task.dispatch",
            json!({
                "task_id":task,"purpose":"work","note":BRIEF,"to":{"kind":"role","role_id":role},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&dispatched)["queued_dispatch"]["attempt"], 2);
    let launch = dialogue.launch();
    assert_eq!(launch.session, source.session);
    let next = json!({"id":terminal["id"],"generation":2});
    let mut peer = verified_claude(&core, &next, &launch, true).await;
    let frame = wait("the queued brief", || {
        dialogue.told.lock().unwrap().get(1).cloned()
    })
    .await;
    let prompt = frame["message"]["content"].as_str().unwrap();
    assert_eq!(prompt.matches(BRIEF).count(), 1, "{frame}");
    hook(
        &mut peer,
        &next,
        "UserPromptSubmit",
        json!({
            "hook_event_name":"UserPromptSubmit","session_id":launch.session,"prompt":prompt,
        }),
    )
    .await;
    let shared = store(&core);
    let queued = || {
        shared
            .lock()
            .unwrap()
            .role_queued_mail(role.as_str().unwrap())
            .unwrap()
    };
    let before = queued();
    let (mut reader, _) = core.capability(&launch).await;
    // Only take the older note. Reading the whole inbox here would consume the bug.
    let inbox = reader.req("mail.inbox", json!({"limit":1})).await;
    assert_eq!(ok(&inbox)["messages"][0]["id"], note["id"], "{inbox}");
    ok(&reader
        .req("mail.ack", json!({"message_ids":[note["id"]]}))
        .await);
    finish.send(()).unwrap();

    let service = core.service();
    let id = terminal["id"].as_str().unwrap();
    let path = queue_path(
        service.platform.paths.as_ref(),
        id,
        launch.session.parse().unwrap(),
    );
    let turn = frame["uuid"].as_str().unwrap().parse().unwrap();
    wait("the result for the initial user message", || {
        let view = Queue::load(&path).ok()?.view(Some(turn), true);
        (view.submission?.state == ManagedTurnState::Complete).then_some(())
    })
    .await;
    hook(
        &mut peer,
        &next,
        "Stop",
        json!({
            "hook_event_name":"Stop","session_id":launch.session,"background_tasks":[],
        }),
    )
    .await;
    wait("the dialogue at its prompt", || {
        (adapter(&core, &next)?["binding"]["state"] == "waiting_input").then_some(())
    })
    .await;
    // managed::tick decides about idle mail before this existing watcher callback.
    // The result-processing tick itself can still have seen the turn as busy.
    let (seen, passed) = mpsc::channel();
    service.pty.pause_before_adapter_store(id, move || {
        seen.send(()).unwrap();
    });
    passed.recv_timeout(BOUND).expect("the idle mail decision");
    let view = Queue::load(&path).unwrap().view(Some(turn), true);
    if view.current.is_some_and(|current| current.mail) {
        wait("the extra user frame", || {
            (dialogue.told() > 1).then_some(())
        })
        .await;
    }
    let frames = dialogue.told.lock().unwrap().clone();
    let unread = queued();
    assert_eq!(
        frames[1..].len(),
        1,
        "the queued launch sent another user frame: {frames:?}"
    );
    assert!(unread.is_empty(), "the launch left unread mail");
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].id, note["id"].as_str().unwrap());
    assert_eq!(
        prompt
            .matches(&crate::agents::open_wait::read_mail(1))
            .count(),
        1
    );
    assert!(dialogue.launches.lock().unwrap().try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_before_a_dialogue_replay_returns_the_queued_brief_on_exit() {
    use super::dispatch_wake::terminal_call;
    use crate::wire::tasks::TaskMailDeliveryState;

    let (core, vendor, mut owner, pair) = fixture().await;
    let dialogue = Dialogue::install(&core).await;
    assert!(dialogue.is_some() || ade_platform::host_os() != ade_platform::HostOs::Linux);
    let Some(dialogue) = dialogue else {
        return;
    };
    vendor.says(20, now() + 60 * MINUTE);
    let (worker, task, source) = stopped_dialogue_worker(&core, &mut owner, &pair, &dialogue).await;
    let role = &worker["role"]["id"];
    let terminal = &worker["terminal"]["id"];
    dialogue.deaf.store(true, Ordering::SeqCst);
    let dispatched = owner.mutation("task.dispatch", json!({
        "task_id":task,"purpose":"work","note":"Count again","to":{"kind":"role","role_id":role},
    }), Uuid::now_v7()).await;
    assert_eq!(ok(&dispatched)["queued_dispatch"]["attempt"], 2);
    let launch = dialogue.launch();
    assert_eq!(launch.session, source.session);
    let next = json!({"id":terminal,"generation":2});
    let _peer = verified_claude(&core, &next, &launch, true).await;
    let frame = wait("the initial frame before replay", || {
        dialogue.told.lock().unwrap().get(1).cloned()
    })
    .await;
    let status = owner.req("dialogue.turn", json!({
        "terminal_id":terminal,"expect_generation":2,"action":{"kind":"status","id":frame["uuid"]},
    })).await;
    assert_eq!(ok(&status)["submission"]["state"], "submitting", "{status}");
    let shared = store(&core);
    let role = role.as_str().unwrap();
    let list = owner
        .req(
            "mail.list",
            json!({
                "project_id":pair.project,"task_id":task,"holder":{"kind":"role","role_id":role},
            }),
        )
        .await;
    let record = ok(&list)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|letter| {
            letter["notice"]["event"] == "dispatched"
                && letter["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Count again"))
        })
        .expect("the dispatch record");
    assert_eq!(record["delivery"]["state"], "delivered");
    assert_eq!(record["delivery"]["deliveries"], 0);
    let mut window = core.owner().await;
    let attached = terminal_call(
        &mut window,
        "terminal.attach",
        json!({"terminal_id":terminal,"mode":"control"}),
    )
    .await;
    terminal_call(
        &mut window,
        "terminal.signal",
        json!({
            "stream":attached["stream"],"expect_generation":2,"signal":"INT",
        }),
    )
    .await;
    let ended = owner
        .req(
            "terminal.wait",
            json!({
                "watch":[{"terminal_id":terminal,"generation":2}],"until":["ended"],"wait_ms":5000,
            }),
        )
        .await;
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    let offline = owner.req("dialogue.turn", json!({
        "terminal_id":terminal,"expect_generation":2,"action":{"kind":"status","id":frame["uuid"]},
    })).await;
    assert!(!ok(&offline)["online"].as_bool().unwrap());
    assert_eq!(ok(&offline)["submission"]["state"], "unknown", "{offline}");
    let unread = shared.lock().unwrap().role_queued_mail(role).unwrap();
    let copies: Vec<_> = unread
        .iter()
        .filter(|letter| letter.id == record["id"].as_str().unwrap())
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].delivery.state, TaskMailDeliveryState::Queued);
    assert_eq!(copies[0].delivery.deliveries, 0);
    assert_eq!(copies[0].text, record["text"].as_str().unwrap());
}

/// Who may bring this role back, and after which stops. Returns the revision for the next change:
/// it rises with the authority, not with a switch.
async fn allow(
    owner: &mut Client,
    role: &Role,
    authority: &str,
    after: &[&str],
    revision: u64,
) -> u64 {
    let saved = owner
        .req(
            "role.recovery.set",
            json!({"role_id": role.id, "on_reboot": after.contains(&"reboot"),
                   "on_reset": after.contains(&"reset"), "on_crash": after.contains(&"crash"),
                   "authority": authority, "expect_revision": revision}),
        )
        .await;
    let recovery = &ok(&saved)["role"]["recovery"];
    assert_eq!(recovery["authority"], authority);
    recovery["revision"].as_u64().unwrap()
}

/// The limit that ended at `reset` was read while it stood, and the account has had room for more
/// than a minute.
async fn has_room_after(core: &Core, pair: &Pair, role: &Role, reset: i64) {
    let stood = traced(core, STANDS);
    two_hours_ago(core, pair, &[role], reset);
    two_looks(core).await;
    assert_eq!(awaited(core, role), Some((reset, false)));
    let after = (2, now() + 300 * MINUTE);
    five_hour(core, &pair.first, after, now() - MINUTE - 1000);
    wait("the second look", || {
        (traced(core, STANDS) > stood).then_some(())
    })
    .await;
}

/// The account's own answer, taken after the stop, has room, and the client's minute is over.
async fn answers_with_room(core: &Core, pair: &Pair) {
    // The core has read the account at the limit by then, so nothing of its own lands on this
    // answer.
    two_looks(core).await;
    let (proved, stood) = (traced(core, PROVED), traced(core, STANDS));
    five_hour(core, &pair.first, (60, now() + 300 * MINUTE), now());
    wait("the proof", || {
        (traced(core, PROVED) > proved).then_some(())
    })
    .await;
    core.service().pty.age_reset_proofs(MINUTE + 1000);
    wait("the second look", || {
        (traced(core, STANDS) > stood).then_some(())
    })
    .await;
}

/// What the history says of the lines to this role: the reason, the reset and the turn.
fn lines(core: &Core, role: &Role) -> Vec<(String, Option<i64>, Option<String>)> {
    let db = core.db();
    let mut rows = db
        .prepare(
            "SELECT reason, due_at, op_id FROM recovery_history
             WHERE role_id = ?1 AND kind = 'continuation' ORDER BY seq",
        )
        .unwrap();
    rows.query_map([role.id.as_str()], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn reasons(core: &Core, role: &Role) -> Vec<String> {
    lines(core, role).into_iter().map(|row| row.0).collect()
}

async fn decided(core: &Core, role: &Role, expected: &[&str]) {
    wait("the decision about the line", || {
        (reasons(core, role).len() >= expected.len()).then_some(())
    })
    .await;
    assert_eq!(reasons(core, role), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_gets_one_line_for_a_reset_and_another_for_the_next_window() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room_after(&core, &pair, &role, reset).await;
    decided(&core, &role, &["sent", "delivered"]).await;
    let told = dialogue.told.lock().unwrap()[0].clone();
    let text = told["message"]["content"].as_str().unwrap();
    assert!(text.starts_with("adehq: "), "{text}");
    let turn = told["uuid"].as_str().map(String::from);
    for (reason, due_at, op_id) in lines(&core, &role) {
        assert_eq!((due_at, op_id), (Some(reset), turn.clone()), "{reason}");
    }

    // It came to the same limit again: this reset had its line.
    has_room_after(&core, &pair, &role, reset).await;
    decided(&core, &role, &["sent", "delivered", "already_sent"]).await;
    two_looks(&core).await;
    assert_eq!(dialogue.told(), 1);

    has_room_after(&core, &pair, &role, reset + 10 * MINUTE).await;
    let both = ["sent", "delivered", "already_sent", "sent", "delivered"];
    decided(&core, &role, &both).await;
    assert_eq!(dialogue.told(), 2);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_gets_no_line_without_the_switch_or_once_it_is_turned_off() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    waits_for(&mut owner, &pair, &role, "limit_reset").await;
    assert_eq!(dialogue.told(), 0);

    // The other switches do not stand for this one, and somebody else's authority is not adehq's.
    let mut revision = allow(&mut owner, &role, "ade", &["reset"], 0).await;
    core.launch(&mut owner, &pair.project, &pair.first.id, "duty", "duty")
        .await;
    let all = &["reset", "reboot", "crash"][..];
    let others = [
        ("ade", &["reboot", "crash"][..]),
        ("duty", all),
        ("none", all),
    ];
    for (authority, after) in others {
        revision = allow(&mut owner, &role, authority, after, revision).await;
        let reset = now() - 20 * MINUTE;
        has_room_after(&core, &pair, &role, reset).await;
        waits_for(&mut owner, &pair, &role, "limit_reset").await;
        two_looks(&core).await;
        assert_eq!(awaited(&core, &role), Some((reset, true)), "{authority}");
        assert_eq!(dialogue.told(), 0, "{authority} {after:?}");
    }
    assert!(lines(&core, &role).is_empty());
}

/// The core stops while Claude has not said that it got the line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_was_on_its_way_when_the_core_stopped_is_not_sent_again() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset", "reboot"], 0).await;
    dialogue.deaf.store(true, Ordering::SeqCst);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["sent"]).await;
    wait("the line", || (dialogue.told() == 1).then_some(())).await;

    drop(role.peer);
    drop(owner);
    core.restart();
    let _owner = core.owner().await;
    let launch = dialogue.launch();
    assert!(launch.args.iter().any(|arg| arg == "--resume"));
    let mut terminal = role.terminal.clone();
    terminal["generation"] = json!(2);
    let peer = verified_claude(&core, &terminal, &launch, true).await;
    let role = Role {
        id: role.id,
        terminal,
        launch,
        peer,
    };
    decided(&core, &role, &["sent", "unconfirmed"]).await;
    two_looks(&core).await;
    assert_eq!(dialogue.told(), 1);
}

const NOTICE: &str = "notifications.owner_limit_reset";

/// What the tab waits for the person with, as a client is shown it.
async fn waits(owner: &mut Client, pair: &Pair, role: &Role) -> Value {
    let listed = owner
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["waits"].clone()
}

async fn waits_for(owner: &mut Client, pair: &Pair, role: &Role, reason: &str) -> Value {
    let until = Instant::now() + BOUND;
    loop {
        let wait = waits(owner, pair, role).await;
        if wait["reason"] == reason {
            return wait;
        }
        assert!(Instant::now() < until, "waiting for {reason}: {wait}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn go_on(role: &Role, wait: &Value) -> Value {
    json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
           "session": "resume", "go_on": wait, "grace_ms": 0})
}

/// The first generation still runs and stands, and nothing was started in its place.
async fn untouched(core: &Core, owner: &mut Client, pair: &Pair, role: &Role, wait: &Value) {
    assert_eq!(role.state(core), "at_limit");
    assert_eq!(waits(owner, pair, role).await, *wait);
    assert!(reasons(core, role).is_empty());
    assert_no_launch(core);
}

/// The person's press: the same session starts again with adehq's line.
async fn pressed(core: &Core, owner: &mut Client, role: Role, wait: &Value) -> (Role, String) {
    let args = go_on(&role, &wait["id"]);
    let op = Uuid::now_v7();
    let answer = owner.mutation("agent.relaunch", args.clone(), op).await;
    let result = ok(&answer).clone();
    let launch = last_launch(core);
    assert_eq!(launch.session, role.launch.session);
    assert!(launch.args.iter().any(|arg| arg == "--resume"));
    let line = launch.args.iter().find(|arg| arg.starts_with("adehq: "));
    let line = line.expect("the restart carries the line").clone();
    // A lost answer that is asked for again, and a second press.
    let again = owner.mutation("agent.relaunch", args.clone(), op).await;
    assert_eq!(ok(&again)["terminal"]["generation"], 2);
    let second = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(second["error"]["code"], "generation_mismatch", "{second}");
    assert_no_launch(core);
    let sent = lines(core, &role);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0.as_str(), &sent[0].2),
        ("sent", &Some(op.to_string()))
    );
    let terminal =
        json!({"id": role.terminal["id"], "generation": result["terminal"]["generation"]});
    let role = Role {
        id: role.id,
        terminal,
        launch,
        peer: role.peer,
    };
    (role, line)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_without_the_switch_waits_once_and_goes_on_when_the_person_says_so() {
    if !require_probe() {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (core, _vendor, mut owner, pair) = with_pair(core).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    super::wait("the notice", || (traced(&core, NOTICE) > 0).then_some(())).await;
    two_looks(&core).await;
    assert_eq!(traced(&core, NOTICE), 1, "one wait, one notice");
    untyped(&role);

    // A press on a button that stands for an earlier limit.
    let stale = owner
        .mutation(
            "agent.relaunch",
            go_on(&role, &json!("limit_reset:1:1")),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(stale["error"]["code"], "conflict", "{stale}");
    // The restart brings the session back as it was, with no text of another's.
    for (field, value) in [
        ("prompt", json!("Do something else")),
        ("model", json!("claude-opus-5-5")),
        ("account_id", json!(pair.second.id)),
        ("session", json!("new")),
    ] {
        let mut args = go_on(&role, &wait["id"]);
        args[field] = value;
        let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        assert_eq!(
            refused["error"]["code"], "invalid_argument",
            "{field}: {refused}"
        );
    }
    untouched(&core, &mut owner, &pair, &role, &wait).await;

    let (mut role, line) = pressed(&core, &mut owner, role, &wait).await;
    role.peer = verified_claude(&core, &role.terminal, &role.launch, true).await;
    let path = transcript(&role.launch);
    let said = json!({"type": "user", "timestamp": timestamp(now()), "uuid": Uuid::now_v7(),
                      "sessionId": role.launch.session,
                      "message": {"role": "user", "content": line}});
    let before = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{before}{said}\n")).unwrap();
    decided(&core, &role, &["sent", "delivered"]).await;
    assert!(waits(&mut owner, &pair, &role).await.is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continuation_after_reset_cannot_start_on_an_owned_key_without_a_limit() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (core, _vendor, mut owner, pair) = with_pair(core).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    super::key_without_limit::mark_key_without_limit(&core, &pair.first);
    let refused = owner
        .mutation("agent.relaunch", go_on(&role, &wait["id"]), Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["reason"], "key_spending_off",
        "{refused}"
    );
    assert_eq!(role.state(&core), "at_limit");
    assert_no_launch(&core);
}

/// The switch lets adehq restart the agent in a terminal, and never write into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_with_the_switch_is_restarted_once_and_nothing_is_typed() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room_after(&core, &pair, &role, reset).await;
    let role = restart::restarted(&core, role, reset).await;
    two_looks(&core).await;
    untyped(&role);
    assert_no_launch(&core);
    assert_eq!(reasons(&core, &role), ["sent"]);
    // Nobody was asked for anything.
    assert!(waits(&mut owner, &pair, &role).await.is_null());
    assert_eq!(traced(&core, NOTICE), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_gate_refuses_the_restart_and_leaves_the_agent_as_it_is() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let ceiling = |percent: Option<u8>| {
        core.db()
            .execute(
                "UPDATE accounts SET limit_ceiling_percent = ?1 WHERE id = ?2",
                params![percent, pair.first.id],
            )
            .unwrap();
    };
    // 2% is used.
    ceiling(Some(1));
    let refused = owner
        .mutation("agent.relaunch", go_on(&role, &wait["id"]), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    assert_eq!(refused["error"]["details"]["reason"], "ceiling_reached");
    untouched(&core, &mut owner, &pair, &role, &wait).await;
    ceiling(None);
    pressed(&core, &mut owner, role, &wait).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_the_plan_moved_off_the_chosen_account_goes_on_where_its_session_is() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    // The person chose the second account and the plan took the role off it. It has room again,
    // and the wait is of the session on the first one.
    super::choice::choose(&core, &role.id, &pair.second);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let (role, _line) = pressed(&core, &mut owner, role, &wait).await;
    assert_home(&role.launch, &pair.first);
    let store = core.service().store_handle().unwrap();
    let chosen = store
        .lock()
        .unwrap()
        .role_choice(role.id.as_str().unwrap())
        .unwrap();
    assert_eq!(chosen.map(|(_, account)| account), Some(pair.second.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_line_of_a_restart_that_shows_up_nowhere_becomes_a_wait_of_its_own() {
    if !require_probe() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 1000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, _vendor, mut owner, pair) = with_pair(core).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let (mut role, _line) = pressed(&core, &mut owner, role, &wait).await;
    // Its time begins with the proof of the session.
    two_looks(&core).await;
    assert_eq!(reasons(&core, &role), ["sent"]);
    role.peer = verified_claude(&core, &role.terminal, &role.launch, true).await;
    decided(&core, &role, &["sent", "unconfirmed"]).await;
    waits_for(&mut owner, &pair, &role, "resumed_idle").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_without_the_switch_waits_and_is_written_to_rather_than_restarted() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let refused = owner
        .mutation("agent.relaunch", go_on(&role, &wait["id"]), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "unsupported", "{refused}");
    untouched(&core, &mut owner, &pair, &role, &wait).await;
    assert_eq!(dialogue.told(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_keeps_the_line_back_until_it_is_over() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    hold(&core, &pair.project, &pair.first).await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["account"]).await;
    waits_for(&mut owner, &pair, &role, "limit_reset").await;
    // It is decided once, not at every look.
    two_looks(&core).await;
    assert_eq!(reasons(&core, &role), ["account"]);
    assert_eq!(dialogue.told(), 0);

    // The hold runs out, and nobody says so.
    write_hold(&store(&core), &pair.first.id, now() - 1);
    decided(&core, &role, &["account", "sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
    assert_no_launch(&core);
}

/// A session that already ran on the account goes on during the hold and uses up the new window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_used_up_during_a_hold_is_awaited_when_the_hold_is_over() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    hold(&core, &pair.project, &pair.first).await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["account"]).await;
    let next = now() - 5 * MINUTE;
    five_hour(&core, &pair.first, (100, next), now() - 6 * MINUTE);
    two_looks(&core).await;

    write_hold(&store(&core), &pair.first.id, now() - 1);
    two_looks(&core).await;
    assert_eq!(awaited(&core, &role), Some((next, false)));
    assert!(waits(&mut owner, &pair, &role).await.is_null());
    assert_eq!(reasons(&core, &role), ["account"]);
    assert_eq!(dialogue.told(), 0);

    let after = (2, now() + 300 * MINUTE);
    five_hour(&core, &pair.first, after, now() - MINUTE - 1000);
    decided(&core, &role, &["account", "sent", "delivered"]).await;
    assert_eq!(lines(&core, &role)[1].1, Some(next));
    two_looks(&core).await;
    assert_eq!(dialogue.told(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_refuses_the_restart_until_it_is_lifted() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let held = hold(&core, &pair.project, &pair.first).await;
    let refused = owner
        .mutation("agent.relaunch", go_on(&role, &wait["id"]), Uuid::now_v7())
        .await;
    assert_held(&refused, &pair.first, &held);
    assert_eq!(refused["error"]["admitted"], false, "{refused}");
    untouched(&core, &mut owner, &pair, &role, &wait).await;
    lift(&core, &pair.project, &held).await;
    pressed(&core, &mut owner, role, &wait).await;
}

/// The restart was admitted and waits for the agent to be idle before it stops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_set_between_the_check_and_the_stop_leaves_the_agent_running() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let mut args = go_on(&role, &wait["id"]);
    args["wait_ms"] = json!(60_000);
    let op = Uuid::now_v7();
    let mut other = core.owner().await;
    let press = tokio::spawn(async move { other.mutation("agent.relaunch", args, op).await });
    super::wait("the restart to be admitted", || {
        core.db()
            .query_row(
                "SELECT state FROM operations WHERE op_id = ?1",
                [op.to_string()],
                |row| row.get::<_, String>(0),
            )
            .is_ok_and(|state| state == "running")
            .then_some(())
    })
    .await;
    let held = hold(&core, &pair.project, &pair.first).await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    assert_held(&press.await.unwrap(), &pair.first, &held);
    untouched(&core, &mut owner, &pair, &role, &wait).await;
}

/// The line for room has no reset. After one that met the limit, adehq writes no second one for
/// room, until a turn has ended well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_gets_one_line_for_room_until_a_turn_ends_well() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let mut role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    answers_with_room(&core, &pair).await;
    decided(&core, &role, &["sent", "delivered"]).await;
    for (reason, due_at, _) in lines(&core, &role) {
        assert_eq!(due_at, None, "{reason}");
    }

    meets_its_limit(&core, &mut role).await;
    answers_with_room(&core, &pair).await;
    decided(&core, &role, &["sent", "delivered", "already_sent"]).await;
    two_looks(&core).await;
    assert_eq!(dialogue.told(), 1);
    let row = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    assert_eq!(row["by_room"], true, "{row}");

    ends_a_turn_well(&core, &mut role).await;
    meets_its_limit(&core, &mut role).await;
    answers_with_room(&core, &pair).await;
    let both = ["sent", "delivered", "already_sent", "sent", "delivered"];
    decided(&core, &role, &both).await;
    assert_eq!(dialogue.told(), 2);
}

/// A turn of the role's is cut by its limit.
async fn meets_its_limit(core: &Core, role: &mut Role) {
    role.reports("UserPromptSubmit", json!({"prompt": "And the tests"}))
        .await;
    role.reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the limit", || {
        (role.state(core) == "at_limit").then_some(())
    })
    .await;
}

/// A turn of the role's ends by itself.
async fn ends_a_turn_well(core: &Core, role: &mut Role) {
    role.reports(
        "UserPromptSubmit",
        json!({"prompt": "Try once more", "prompt_id": "successful-after-room"}),
    )
    .await;
    role.reports(
        "Stop",
        json!({"background_tasks": [], "prompt_id": "successful-after-room"}),
    )
    .await;
    wait("the end of the turn", || {
        (role.state(core) == "waiting_input").then_some(())
    })
    .await;
}
