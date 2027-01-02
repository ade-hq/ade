//! adehq restarts a role in a terminal by itself after its limit has reset, unless something
//! stands in the way (docs/contracts/recovery.md, a terminal: a restart).
use ade_platform::Signal;

use super::{super::all_accounts::works_on_all, *};
use crate::{
    agents::{continuation, open_wait},
    notifications::Language,
    pty::tests_hook::{self, Gate},
    supervisor::duty,
    wire::agents::RecoveryCause,
};

mod asked_before_the_line;
mod claude_reading_time;
mod in_settings;
mod reading_time;
mod unnamed_token;

/// The commands that the turns of the fixture's Claude start.
struct Commands {
    asked: Mutex<Vec<&'static str>>,
    built: AtomicBool,
    started: Mutex<mpsc::Receiver<u32>>,
}

impl Commands {
    /// `build` runs until it is `built`. `shell` runs `wait` and stays for it, as a client's shell
    /// does around `ade event wait`.
    fn install(core: &mut Core) -> Arc<Self> {
        let (started, pids) = mpsc::channel();
        let commands = Arc::new(Self {
            asked: Mutex::default(),
            built: AtomicBool::new(false),
            started: Mutex::new(pids),
        });
        let stays = |ctx: &ProcCtx| while ctx.sleep(Duration::from_millis(20)).is_ok() {};
        let build = (commands.clone(), started.clone());
        core.machine.register_program(
            "build",
            Arc::new(move |ctx: ProcCtx, _| {
                build.1.send(ctx.pid()).unwrap();
                while !build.0.built.load(Ordering::Acquire) {
                    if ctx.sleep(Duration::from_millis(20)).is_err() {
                        return;
                    }
                }
                ctx.exit(0);
            }),
        );
        core.machine.register_program(
            "wait",
            Arc::new(move |ctx: ProcCtx, _| {
                started.send(ctx.pid()).unwrap();
                stays(&ctx);
            }),
        );
        core.machine.register_program(
            "shell",
            Arc::new(move |ctx: ProcCtx, _| {
                ctx.spawn_child("wait".into(), Vec::new(), false).unwrap();
                stays(&ctx);
            }),
        );
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let asked = commands.clone();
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
                    ["mcp", "serve"] => claude_answers::answer(&ctx),
                    ["--safe-mode", ..] => ctx.write_out(b"unreadable\n").unwrap(),
                    _ => {
                        let session = args
                            .windows(2)
                            .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                            .unwrap()[1]
                            .clone();
                        let launch = Launch {
                            pid: ctx.pid(),
                            env: ctx.environment().clone(),
                            session,
                            args,
                            input_bytes: Default::default(),
                        };
                        send.send(launch).unwrap();
                        loop {
                            for name in asked.asked.lock().unwrap().drain(..) {
                                ctx.spawn_child(name.into(), Vec::new(), false).unwrap();
                            }
                            match ctx.next_event(true, Duration::from_millis(20)) {
                                Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) => {}
                                Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                            }
                        }
                    }
                }
            }),
        );
        commands
    }

    /// The agent runs this command; the process that it is about.
    fn run(&self, name: &'static str) -> u32 {
        self.asked.lock().unwrap().push(name);
        let started = self.started.lock().unwrap();
        started.recv_timeout(BOUND).expect("the command started")
    }

    /// A role whose turn started these commands and was then cut by its limit.
    async fn limited<const N: usize>(
        &self,
        core: &Core,
        owner: &mut Client,
        pair: &Pair,
        set: &str,
        names: [&'static str; N],
    ) -> (Role, [u32; N]) {
        let (started, launch) = core
            .launch(owner, &pair.project, &pair.first.id, set, set)
            .await;
        let terminal = started["terminal"].clone();
        let peer = verified_claude(core, &terminal, &launch, false).await;
        let mut role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        role.reports("UserPromptSubmit", json!({"prompt": "Fix the build"}))
            .await;
        wait("the turn", || (role.state(core) == "running").then_some(())).await;
        let pids = names.map(|name| self.run(name));
        role.reports("StopFailure", json!({"error": "rate_limit"}))
            .await;
        wait("what the turn left", || {
            (adapter(core, &role.terminal)?["turn"]["end"]["processes"] == "goes_on").then_some(())
        })
        .await;
        (role, pids)
    }
}

/// `has_room_after` for a tab that has had several generations.
async fn has_room(core: &Core, pair: &Pair, role: &Role, reset: i64) {
    let stood = traced(core, STANDS);
    under_lock(core, || {
        let moved = core
            .db()
            .execute(
                "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.binding.state_since', ?3)
                 WHERE terminal_id = ?1 AND n = ?2",
                params![
                    role.terminal["id"].as_str(),
                    role.terminal["generation"].as_i64(),
                    timestamp(now() - 120 * MINUTE)
                ],
            )
            .unwrap();
        assert_eq!(moved, 1);
        pair.first
            .reading_at(core, 100, reset, now() - 110 * MINUTE);
    });
    two_looks(core).await;
    assert_eq!(awaited(core, role), Some((reset, false)));
    room(core, pair, MINUTE + 1000);
    wait("the second look", || {
        (traced(core, STANDS) > stood).then_some(())
    })
    .await;
}

/// The account was read `ago` and had room.
fn room(core: &Core, pair: &Pair, ago: i64) {
    let after = (2, now() + 300 * MINUTE);
    five_hour(core, &pair.first, after, now() - ago);
}

/// The agent stands as it stood, and the tab says why adehq did not restart it.
async fn held_back(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    role: &Role,
    obstacle: &str,
) -> Value {
    let until = Instant::now() + BOUND;
    loop {
        let wait = waits(owner, pair, role).await;
        if wait["reason"] == "limit_reset" && wait["obstacle"] == obstacle {
            break;
        }
        assert!(Instant::now() < until, "waiting for {obstacle}: {wait}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    two_looks(core).await;
    let wait = waits(owner, pair, role).await;
    assert_eq!(wait["obstacle"], obstacle, "{wait}");
    assert_eq!(role.state(core), "at_limit", "{obstacle}");
    assert_no_launch(core);
    wait
}

pub(super) fn ended(core: &Core, role: &Role, generation: i64) -> Option<String> {
    core.db()
        .query_row(
            "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = ?2",
            params![role.terminal["id"].as_str(), generation],
            |row| row.get(0),
        )
        .unwrap_or_default()
}

/// The next generation resumes the same session with adehq's line.
fn goes_on_as(core: &Core, role: Role, generation: i64) -> Role {
    let launch = last_launch(core);
    assert_eq!(launch.session, role.launch.session);
    assert!(launch.args.iter().any(|arg| arg == "--resume"));
    let line = launch.args.iter().any(|arg| arg.starts_with("adehq: "));
    assert!(line, "the agent is told to go on: {:?}", launch.args);
    Role {
        terminal: json!({"id": role.terminal["id"], "generation": generation}),
        launch,
        ..role
    }
}

/// adehq restarted the role, and its history says so.
pub(super) async fn restarted(core: &Core, role: Role, reset: i64) -> Role {
    let before = role.terminal["generation"].as_i64().unwrap();
    untyped(&role);
    let role = goes_on_as(core, role, before + 1);
    assert_eq!(ended(core, &role, before).as_deref(), Some("core_stop"));
    let told: (String, String, i64) = core
        .db()
        .query_row(
            "SELECT source, reason, due_at FROM recovery_history
             WHERE role_id = ?1 AND to_generation = ?2 AND kind = 'continuation'
             ORDER BY seq LIMIT 1",
            params![role.id.as_str(), before + 1],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(told, ("core".into(), "sent".into(), reset));
    assert_eq!(episodes(core, &role), 0, "it is no recovery after a stop");
    role
}

fn episodes(core: &Core, role: &Role) -> i64 {
    core.db()
        .query_row(
            "SELECT count(*) FROM recovery_episodes WHERE role_id = ?1",
            [role.id.as_str()],
            |row| row.get(0),
        )
        .unwrap()
}

/// One value of the generation's stored binding.
fn bind(core: &Core, role: &Role, path: &str, value: &str) {
    let moved = under_lock(core, || {
        core.db().execute(
            "UPDATE generations SET launch = json_set(launch, ?2, ?3) WHERE terminal_id = ?1",
            params![
                role.terminal["id"].as_str(),
                format!("$.adapter.binding.{path}"),
                value
            ],
        )
    });
    assert_eq!(moved.unwrap(), 1);
}

fn account(core: &Core, account: &Account, column: &str, value: Option<&str>) {
    core.db()
        .execute(
            &format!("UPDATE accounts SET {column} = ?1 WHERE id = ?2"),
            params![value, account.id],
        )
        .unwrap();
}

fn types(core: &Core, role: &Role, data: &[u8]) {
    let terminal = role.terminal["id"].as_str().unwrap();
    core.service().pty.test_type(terminal, data);
}

/// The core's own restart of the role, held between its last check and its stop. A case that fails
/// lets it go on, since the core cannot stop before that.
struct Parked(Arc<Gate>);

impl Parked {
    fn of(core: &Core, role: &Role) -> Self {
        let terminal = role.terminal["id"].as_str().unwrap();
        Self(core.service().pty.park_restart_of(terminal))
    }

    /// The role's next recovery attempt, held once it has judged the account and before its wait
    /// is written.
    fn attempt(core: &Core, role: &Role) -> Self {
        let role = role.id.as_str().unwrap();
        Self(core.service().pty.park_attempt_of(role))
    }

    /// The next look that would write the line to the role's dialogue, held once the client has said
    /// who pays.
    fn line(core: &Core, role: &Role) -> Self {
        let terminal = role.terminal["id"].as_str().unwrap();
        Self(core.service().pty.park_line_of(terminal))
    }

    fn arrives(&self) {
        assert!(self.0.parks_within(BOUND), "waiting for the restart");
    }
}

impl Drop for Parked {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Each step puts the next obstacle in place before it takes the last one away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatever_stands_in_the_way_at_the_role_holds_the_restart_back_alone() {
    if !require_probe() {
        return;
    }
    // At one look a second: at twenty the restart at the end did not come now and then.
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let (core, _vendor, mut owner, pair) = with_pair(core).await;
    core.launch(&mut owner, &pair.project, &pair.first.id, "duty", "duty")
        .await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "off").await;
    let revision = allow(&mut owner, &role, "ade", &["reboot", "crash"], 0).await;
    held_back(&core, &mut owner, &pair, &role, "off").await;
    let all = ["reset", "reboot", "crash"];
    let revision = allow(&mut owner, &role, "duty", &all, revision).await;
    held_back(&core, &mut owner, &pair, &role, "other_authority").await;

    bind(&core, &role, "client", "antigravity");
    allow(&mut owner, &role, "ade", &["reset"], revision).await;
    held_back(&core, &mut owner, &pair, &role, "unsupported").await;
    bind(&core, &role, "session.verification", "unverified");
    bind(&core, &role, "client", "claude_code");
    held_back(&core, &mut owner, &pair, &role, "unverified").await;
    assert!(lines(&core, &role).is_empty());

    bind(&core, &role, "session.verification", "verified");
    restarted(&core, role, reset).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatever_stands_in_the_way_at_the_account_holds_the_restart_back_alone() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    // The paid API and a plan that can be overrun.
    account(&core, &pair.first, "kind", Some("api_key"));
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "metered").await;
    account(&core, &pair.first, "overage", Some("possible"));
    account(&core, &pair.first, "kind", Some("subscription"));
    held_back(&core, &mut owner, &pair, &role, "metered").await;

    write_hold(&store(&core), &pair.first.id, now() + 60 * MINUTE);
    account(&core, &pair.first, "overage", Some("none"));
    held_back(&core, &mut owner, &pair, &role, "account_held").await;

    let aside = pair.first.home.with_extension("aside");
    fs::rename(&pair.first.home, &aside).unwrap();
    write_hold(&store(&core), &pair.first.id, now() - 1);
    held_back(&core, &mut owner, &pair, &role, "home").await;

    // Another agent used the new window up.
    let used_up = (100, now() + 300 * MINUTE);
    five_hour(&core, &pair.first, used_up, now());
    fs::rename(&aside, &pair.first.home).unwrap();
    held_back(&core, &mut owner, &pair, &role, "limit_again").await;

    // Too old for a start, and the account does not answer a new reading.
    room(&core, &pair, 10 * MINUTE);
    held_back(&core, &mut owner, &pair, &role, "no_reading").await;

    // 2% is used.
    account(&core, &pair.first, "limit_ceiling_percent", Some("1"));
    room(&core, &pair, 0);
    held_back(&core, &mut owner, &pair, &role, "gate").await;
    assert!(lines(&core, &role).is_empty());

    account(&core, &pair.first, "limit_ceiling_percent", None);
    restarted(&core, role, reset).await;
}

/// Event: a person named an account that can charge extra for one agent, and its limit has reset at
/// night. Their word was for their own start, and nobody is there for this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_named_by_a_person_that_can_charge_extra_is_not_restarted_without_them() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    works_on_all(&core, &pair.project);
    account(&core, &pair.first, "overage", Some("possible"));
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "metered").await;
    assert!(lines(&core, &role).is_empty());

    account(&core, &pair.first, "overage", Some("none"));
    restarted(&core, role, reset).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_a_reading_leaves_the_one_restart_for_later() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    write_hold(&store(&core), &pair.first.id, now() + 60 * MINUTE);
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "account_held").await;
    room(&core, &pair, 10 * MINUTE);
    write_hold(&store(&core), &pair.first.id, now() - 1);
    held_back(&core, &mut owner, &pair, &role, "no_reading").await;
    assert!(lines(&core, &role).is_empty());
    assert_eq!(ended(&core, &role, 1), None);

    room(&core, &pair, 0);
    let role = restarted(&core, role, reset).await;
    two_looks(&core).await;
    assert_no_launch(&core);
    assert_eq!(reasons(&core, &role), ["sent"]);
}

/// Nobody else reads the account of a live role, so the core does, and not before that reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_used_up_again_is_read_once_after_its_reset_and_the_agent_goes_on() {
    if !require_probe() {
        return;
    }
    // At the default interval: a gate check that the restart's stop overtakes finds no live
    // session, and takes the reading that is there instead of one of its own.
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    write_hold(&store(&core), &pair.first.id, now() + 60 * MINUTE);
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "account_held").await;

    let asked = vendor.asked();
    vendor.says(2, now() + 300 * MINUTE);
    let next = now() + 5000;
    five_hour(&core, &pair.first, (100, next), now() - 10 * MINUTE);
    write_hold(&store(&core), &pair.first.id, now() - 1);
    let role = restarted(&core, role, reset).await;
    let sent: i64 = core
        .db()
        .query_row(
            "SELECT at FROM recovery_history WHERE role_id = ?1 AND reason = 'sent'",
            [role.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(sent >= next, "{} ms before the reset", next - sent);
    assert_eq!(vendor.asked(), asked + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_after_the_stop_leaves_the_restart_to_the_person() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    types(&core, &role, b"h");
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    let wait = held_back(&core, &mut owner, &pair, &role, "typed").await;
    // The button still does it.
    let args = go_on(&role, &wait["id"]);
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    ok(&answer);
    goes_on_as(&core, role, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsent_line_from_before_the_stop_holds_the_restart_back() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    types(&core, &role, b"and then");
    // The limit is moved two hours back.
    let terminal = role.terminal["id"].as_str().unwrap();
    core.service().pty.age_typing(terminal, 180 * MINUTE);
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    held_back(&core, &mut owner, &pair, &role, "unsent").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_sent_during_the_cut_turn_holds_the_restart_back() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    for prompt in ["Go on", "And run the tests"] {
        role.reports("UserPromptSubmit", json!({"prompt": prompt}))
            .await;
    }
    wait("the turn", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;
    role.reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the limit", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    held_back(&core, &mut owner, &pair, &role, "unsent").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_that_still_runs_holds_the_restart_back_until_it_is_done() {
    if !require_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let commands = Commands::install(&mut core);
    let (role, _) = commands
        .limited(&core, &mut owner, &pair, "worker", ["build"])
        .await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "background").await;
    commands.built.store(true, Ordering::Release);
    restarted(&core, role, reset).await;
}

/// As on macOS, where the list of a tab's processes is never whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_of_processes_that_is_not_whole_holds_the_restart_back() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    core.machine
        .set_faults(|faults| faults.members_check_hangs = true);
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    held_back(&core, &mut owner, &pair, &role, "background_unknown").await;
}

/// An open `event.wait` of the role, asked for by this process. It is the longest one there is.
async fn waits_for_mail(core: &Core, role: &Role, pid: u32) -> Client {
    let auth = json!({"scheme": "role-capability", "proof": read_proof(&role.launch)});
    let (mut client, _) = core.hello(pid, Some(auth), FEATURES).await;
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": 60_000});
    client
        .send(&json!({"t": "req", "id": 1, "op": "event.wait", "args": args}))
        .await;
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    let until = Instant::now() + BOUND;
    loop {
        let open = service.mail.waits.calls(terminal, generation);
        let peers = service.control_roles.peers(terminal, generation, &open);
        if peers.contains(&pid) {
            return client;
        }
        assert!(Instant::now() < until, "no wait: {}", client.read().await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A lead has one open at all times: it would never come back otherwise. The line that the
/// restart brings tells it to open the wait again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_roles_own_open_wait_does_not_hold_the_restart_back() {
    if !require_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let commands = Commands::install(&mut core);
    let (role, [waiting, _]) = commands
        .limited(&core, &mut owner, &pair, "worker", ["shell", "build"])
        .await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    let _wait = waits_for_mail(&core, &role, waiting).await;
    held_back(&core, &mut owner, &pair, &role, "background").await;
    // Only the wait and the shell around it are left.
    commands.built.store(true, Ordering::Release);
    restarted(&core, role, reset).await;
}

/// A lead's wait went with its process. The line of the restart goes on with the words that tell it
/// to open one again, and the core knows that whole message in the client's record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_lead_is_told_to_open_its_wait_again() {
    if !require_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let commands = Commands::install(&mut core);
    let (role, [waiting]) = commands
        .limited(&core, &mut owner, &pair, "lead", ["shell"])
        .await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let _wait = waits_for_mail(&core, &role, waiting).await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    let mut role = restarted(&core, role, reset).await;
    let language = Language::English;
    let line = continuation::line(RecoveryCause::Reset, language);
    let told = format!("{line} {}", open_wait::addition(language));
    assert_eq!(first_message(&role.launch), Some(told.as_str()));

    let row = json!({"type": "user", "timestamp": timestamp(now()), "uuid": Uuid::now_v7(),
        "sessionId": role.launch.session, "message": {"role": "user", "content": told}});
    let mut record = fs::OpenOptions::new()
        .append(true)
        .open(transcript(&role.launch))
        .unwrap();
    std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
    role.peer = verified_claude(&core, &role.terminal, &role.launch, true).await;
    decided(&core, &role, &["sent", "delivered"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_belongs_to_no_process_left_holds_the_restart_back() {
    if !require_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let commands = Commands::install(&mut core);
    let (role, [waiting]) = commands
        .limited(&core, &mut owner, &pair, "worker", ["shell"])
        .await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "background").await;
    let _other = waits_for_mail(&core, &role, role.launch.pid).await;
    held_back(&core, &mut owner, &pair, &role, "background").await;
    let _wait = waits_for_mail(&core, &role, waiting).await;
    restarted(&core, role, reset).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_between_the_last_check_and_the_stop_leaves_the_agent_running() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let stop = Parked::of(&core, &role);
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    stop.arrives();
    types(&core, &role, b"h");
    drop(stop);
    held_back(&core, &mut owner, &pair, &role, "typed").await;
    assert!(lines(&core, &role).is_empty());
    assert_eq!(ended(&core, &role, 1), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_that_is_refused_is_tried_again_after_a_minute() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let record = transcript(&role.launch);
    let aside = record.with_extension("aside");
    fs::rename(&record, &aside).unwrap();
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "refused").await;
    fs::rename(&aside, &record).unwrap();
    held_back(&core, &mut owner, &pair, &role, "refused").await;
    core.service().pty.age_reset_proofs(MINUTE);
    restarted(&core, role, reset).await;
}

fn quick_recovery() -> Core {
    looks_often("recovery_watch_ms = 200\nrecovery_retry_ms = 10\n")
}

/// The agent is down by then, so the role's recovery brings it back with the line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_is_refused_after_the_stop_is_left_to_the_recovery() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = with_pair(quick_recovery()).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let stop = Parked::of(&core, &role);
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    stop.arrives();
    account(&core, &pair.first, "limit_ceiling_percent", Some("1"));
    drop(stop);
    wait("the recovery", || {
        (episodes(&core, &role) == 1).then_some(())
    })
    .await;
    assert_eq!(ended(&core, &role, 1).as_deref(), Some("core_stop"));
    assert_no_launch(&core);
    account(&core, &pair.first, "limit_ceiling_percent", None);
    room(&core, &pair, 0);
    goes_on_as(&core, role, 2);
}

/// A role whose recovery has just found the account's ceiling in its way, and is held there.
async fn judged(core: &Core, owner: &mut Client, pair: &Pair) -> (Role, Parked) {
    let role = Role::limited(core, owner, pair, "worker").await;
    allow(owner, &role, "ade", &["reset"], 0).await;
    let stop = Parked::of(core, &role);
    let attempt = Parked::attempt(core, &role);
    has_room(core, pair, &role, now() - 30 * MINUTE).await;
    stop.arrives();
    account(core, &pair.first, "limit_ceiling_percent", Some("1"));
    drop(stop);
    attempt.arrives();
    assert_no_launch(core);
    (role, attempt)
}

/// The next look of a recovery that waits for this reason.
fn next_look(core: &Core, role: &Role, reason: &str) -> Option<i64> {
    core.db()
        .query_row(
            "SELECT due_at FROM recovery_episodes
             WHERE role_id = ?1 AND state = 'waiting' AND wait_reason = ?2",
            params![role.id.as_str(), reason],
            |row| row.get(0),
        )
        .ok()
}

/// What the recovery has waited for so far.
fn waited(core: &Core, role: &Role) -> Vec<String> {
    let db = core.db();
    let mut rows = db
        .prepare(
            "SELECT reason FROM recovery_history
             WHERE role_id = ?1 AND kind = 'waiting' ORDER BY seq",
        )
        .unwrap();
    rows.query_map([role.id.as_str()], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Event: the reader stores a reading between the attempt's look at the account and its wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_that_comes_during_an_attempt_wakes_its_wait() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = with_pair(quick_recovery()).await;
    let (role, attempt) = judged(&core, &mut owner, &pair).await;
    account(&core, &pair.first, "limit_ceiling_percent", None);
    room(&core, &pair, 0);
    drop(attempt);
    let role = goes_on_as(&core, role, 2);
    assert_eq!(waited(&core, &role), ["gate"]);
}

/// The same for the owner's edit of the account, without a new reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_that_comes_during_an_attempt_wakes_its_wait() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = with_pair(quick_recovery()).await;
    let (role, attempt) = judged(&core, &mut owner, &pair).await;
    let lifted = json!({"account_id": pair.first.id, "limit_ceiling_percent": null});
    ok(&owner.req("account.update", lifted).await);
    drop(attempt);
    let role = goes_on_as(&core, role, 2);
    assert_eq!(waited(&core, &role), ["gate"]);
}

/// An attempt that knows nothing current of the account reads it itself, so that reading is no
/// news for the wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_that_an_attempt_took_itself_wakes_no_other_attempt() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = with_pair(quick_recovery()).await;
    let (role, attempt) = judged(&core, &mut owner, &pair).await;
    drop(attempt);
    wait("the wait for the ceiling", || {
        next_look(&core, &role, "gate")
    })
    .await;
    let reset = now() + 60 * MINUTE;
    vendor.says(100, reset);
    let asked = vendor.asked();
    five_hour(&core, &pair.first, (2, reset), now() - 10 * MINUTE);
    let moved = under_lock(&core, || {
        core.db().execute(
            "UPDATE recovery_episodes SET due_at = 0 WHERE role_id = ?1 AND state = 'waiting'",
            [role.id.as_str()],
        )
    });
    assert_eq!(moved.unwrap(), 1);
    let due = wait("the wait for the limit", || {
        next_look(&core, &role, "limit")
    })
    .await;
    assert_eq!(vendor.asked(), asked + 1);

    // Another attempt would have moved the next look.
    for _ in 0..2 {
        duty::tick(&core.service());
    }
    assert_eq!(next_look(&core, &role, "limit"), Some(due));
    assert_eq!(vendor.asked(), asked + 1);
    assert_no_launch(&core);
}

/// Event: the integrated duty asks, and the reading comes while its request looks at the account.
/// The duty is told to wait, and its next request is let through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_that_comes_during_a_request_of_the_duty_lets_its_next_one_through() {
    let (core, _vendor, mut owner, pair) = with_pair(Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    ))
    .await;
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "duty", "duty")
        .await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let (mut desk, _) = core.capability(&launch).await;
    let revision = allow(&mut owner, &role, "duty", &["reset"], 0).await;
    five_hour(&core, &pair.first, (100, now() + 60 * MINUTE), now());
    // The agent's client ends by itself at its limit.
    tests_hook::tree(&core.service().pty, role.terminal["id"].as_str().unwrap())
        .signal(Signal::Terminate)
        .unwrap();
    wait("the recovery", || {
        (episodes(&core, &role) == 1).then_some(())
    })
    .await;

    let request = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
                         "recovery_revision": revision});
    let attempt = Parked::attempt(&core, &role);
    let args = request.clone();
    let asks = tokio::spawn(async move {
        let answer = desk.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        (answer, desk)
    });
    attempt.arrives();
    room(&core, &pair, 0);
    drop(attempt);
    let (refused, mut desk) = asks.await.unwrap();
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "recovery_waiting", "{refused}");
    assert_eq!(details["wait"], "limit", "{refused}");
    assert_no_launch(&core);

    let started = desk
        .mutation("agent.relaunch", request, Uuid::now_v7())
        .await;
    assert_eq!(ok(&started)["terminal"]["generation"], 2);
    assert_eq!(last_launch(&core).session, role.launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_fails_after_the_stop_is_left_to_the_recovery() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = with_pair(quick_recovery()).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let stop = Parked::of(&core, &role);
    has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
    stop.arrives();
    // Where the next generation keeps its settings.
    let state = core.service().platform.paths.dirs().state.clone();
    let terminal = role.terminal["id"].as_str().unwrap();
    fs::write(state.join("agents").join(terminal).join("2"), "taken").unwrap();
    drop(stop);
    let role = goes_on_as(&core, role, 3);
    assert_eq!(ended(&core, &role, 1).as_deref(), Some("core_stop"));
    assert_eq!(ended(&core, &role, 2).as_deref(), Some("spawn_failed"));
    assert_eq!(episodes(&core, &role), 1);
}

/// The restarted agent comes to its limit again.
async fn limited_again(core: &Core, role: Role) -> Role {
    let peer = verified_claude(core, &role.terminal, &role.launch, true).await;
    let mut role = Role { peer, ..role };
    role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
        .await;
    role.reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the limit", || {
        (role.state(core) == "at_limit").then_some(())
    })
    .await;
    role
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_reset_gives_one_restart() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    let role = restarted(&core, role, reset).await;
    let role = limited_again(&core, role).await;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "already_restarted").await;
    // A later reset that was over before that restart gives no second one.
    let later = reset + 10 * MINUTE;
    has_room(&core, &pair, &role, later).await;
    held_back(&core, &mut owner, &pair, &role, "already_restarted").await;
    assert_eq!(awaited(&core, &role), Some((later, true)));
    // As if the restart had come just after that reset: the next one is later than both.
    let moved = core.db().execute(
        "UPDATE recovery_history SET at = ?2 WHERE role_id = ?1",
        params![role.id.as_str(), later + MINUTE],
    );
    assert!(moved.unwrap() > 0);
    let next = later + 10 * MINUTE;
    has_room(&core, &pair, &role, next).await;
    restarted(&core, role, next).await;
}

/// The core stops after the reset and before it acts: the agent comes back once, with one line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_gives_one_restart_across_a_restart_of_the_core() {
    if !require_probe() {
        return;
    }
    let (mut core, _vendor, mut owner, pair) = with_pair(quick_recovery()).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = now() - 30 * MINUTE;
    two_hours_ago(&core, &pair, &[&role], reset);
    two_looks(&core).await;
    room(&core, &pair, 0);
    wait("the proof", || (traced(&core, PROVED) == 1).then_some(())).await;
    assert_no_launch(&core);

    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    let role = goes_on_as(&core, role, 2);
    let role = limited_again(&core, role).await;
    has_room(&core, &pair, &role, reset).await;
    held_back(&core, &mut owner, &pair, &role, "already_restarted").await;
    let sent = reasons(&core, &role);
    assert_eq!(sent.iter().filter(|reason| *reason == "sent").count(), 1);
}

/// What the client of the account said last of who pays.
fn signed_in_with(core: &Core, account: &Account, method: &str) {
    under_lock(core, || {
        let told = "UPDATE accounts SET sign_in =
            json_set(sign_in, '$.state', 'signed_in', '$.method', ?2) WHERE id = ?1";
        let changed = core.db().execute(told, params![account.id, method]);
        assert_eq!(changed.unwrap(), 1);
    });
    println!("{}: subscription, none, {method}", account.id);
}

/// Prints what the core has to go by after the reset, and what it made of it.
async fn print_seen(core: &Core, owner: &mut Client, pair: &Pair, role: &Role, when: &str) {
    let account =
        "SELECT kind || ', overage ' || overage || ', ' || sign_in FROM accounts WHERE id = ?1";
    let account: String = (core.db())
        .query_row(account, [&pair.first.id], |row| row.get(0))
        .unwrap();
    println!("{when}, {}:", timestamp(now()));
    println!("  account: {account}");
    println!("  reading: {}", stored(core, &pair.first));
    let seen = adapter(core, &role.terminal).unwrap_or_default();
    println!("  agent: {}", seen["binding"]);
    println!("  its last turn: {}", seen["turn"]);
    let generation = role.terminal["generation"].as_i64().unwrap();
    println!("  its end: {:?}", ended(core, role, generation));
    println!(
        "  awaited reset, and whether it stands: {:?}",
        awaited(core, role)
    );
    println!("  the tab waits: {}", waits(owner, pair, role).await);
    for stage in [
        "recovery.limit_reset_proved",
        STANDS,
        "recovery.standing_restart",
        "recovery.standing_restart_refused",
        "recovery.limit_look_failed",
    ] {
        println!("  {stage}: {}", traced(core, stage));
    }
    let (episodes, history) = (episodes(core, role), reasons(core, role));
    println!("  episodes: {episodes}, history: {history:?}");
}

/// The reset lets nobody go on where a key pays: the agent stands, and the tab says why.
async fn stands_on_a_key(core: &Core, owner: &mut Client, pair: &Pair, role: &Role) {
    let generation = role.terminal["generation"].as_i64().unwrap();
    let until = Instant::now() + BOUND;
    while waits(owner, pair, role).await["obstacle"] != "metered" {
        let end = ended(core, role, generation);
        let late = Instant::now() >= until;
        if end.is_some() || late {
            print_seen(core, owner, pair, role, "before the failure").await;
        }
        assert_eq!(end, None, "the reset sent the agent on where a key pays");
        assert!(!late, "the tab names no reason");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    print_seen(core, owner, pair, role, "a key pays").await;
    held_back(core, owner, pair, role, "metered").await;
}

/// Event: an agent still stands at its limit, and the person has put a key into the account's
/// settings. The reset lets nobody go on there: the next turn would cost money.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_no_agent_on_where_a_key_pays() {
    if !require_probe() {
        return;
    }
    // An agent of its own for each: none stands on what was found for the one before.
    for method in ["api_key", "api_key_helper", "third_party"] {
        let (core, vendor, mut owner, pair) =
            with_pair(looks_often("reading_min_interval_ms = 1000\n")).await;
        let role = Role::limited(&core, &mut owner, &pair, "worker").await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        signed_in_with(&core, &pair.first, method);
        let reset = now() - 30 * MINUTE;
        has_room(&core, &pair, &role, reset).await;
        stands_on_a_key(&core, &mut owner, &pair, &role).await;
        assert!(lines(&core, &role).is_empty());

        // By the plan's own sign-in the same agent goes on.
        vendor.says(2, now() + 300 * MINUTE);
        room(&core, &pair, 0);
        signed_in_with(&core, &pair.first, "claude.ai");
        restarted(&core, role, reset).await;
    }
}

/// The same in adehq's dialogue, where the agent gets a line and no restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_no_line_to_a_dialogue_where_a_key_pays() {
    for method in ["api_key", "api_key_helper", "third_party"] {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = dialogue.limited(&core, &mut owner, &pair).await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        signed_in_with(&core, &pair.first, method);
        has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
        decided(&core, &role, &["account"]).await;
        waits_for(&mut owner, &pair, &role, "limit_reset").await;
        two_looks(&core).await;
        assert_eq!(reasons(&core, &role), ["account"]);
        assert_eq!(dialogue.told(), 0);
    }
}

/// Event: the account is signed in with a token of the person's own subscription. That pays for the
/// agent that is on it already, so the reset sends that agent on (docs/contracts/accounts.md 1.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_an_agent_on_where_a_token_is_stored() {
    if !require_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) =
        with_pair(looks_often("reading_min_interval_ms = 1000\n")).await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    signed_in_with(&core, &pair.first, "oauth_token");
    let reset = now() - 30 * MINUTE;
    has_room(&core, &pair, &role, reset).await;
    vendor.says(2, now() + 300 * MINUTE);
    room(&core, &pair, 0);
    restarted(&core, role, reset).await;
}

/// The same in adehq's dialogue: the line is written and arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_the_line_to_a_dialogue_where_a_token_is_stored() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    signed_in_with(&core, &pair.first, "oauth_token");
    payer_files::Names::Token.written(&core, &pair.first);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
}

/// A Codex agent at its limit on the first account, which has room since a minute after its reset.
async fn codex_after_its_reset(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    launches: &mpsc::Receiver<Launch>,
    before_the_limit: impl FnOnce(),
) -> Role {
    codex_reset_with(core, owner, pair, launches, |_| before_the_limit()).await
}

async fn codex_reset_with(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    launches: &mpsc::Receiver<Launch>,
    before_the_limit: impl FnOnce(&Role),
) -> Role {
    let role = codex_before_limit(core, owner, pair, launches).await;
    before_the_limit(&role);
    codex_meets_limit(core, owner, pair, &role).await;
    // The first look asks Codex. Its answer has room and must not come over the full reading below,
    // or no look would see a reset to wait for.
    two_looks(core).await;
    // Codex answers at once that there is room, so the proof can be there before the case's own.
    two_hours_ago(core, pair, &[&role], now() - 30 * MINUTE);
    two_looks(core).await;
    room(core, pair, MINUTE + 1000);
    two_looks(core).await;
    print_seen(core, owner, pair, &role, "the first look is over").await;
    core.service().pty.age_reset_proofs(MINUTE);
    role
}

async fn codex_before_limit(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    launches: &mpsc::Receiver<Launch>,
) -> Role {
    core.service().pty.test_queue_turn_gates();
    for account in [&pair.first, &pair.second] {
        account.catalogue(&["gpt-6.2-sol"]);
        super::super::paid_sign_in::trust_hooks(core, account);
        account.reading(core, 20, now() + 60 * MINUTE);
    }
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(core, &pair.project, &accounts, &[], false);
    let started = start_codex(owner, &pair.project, &pair.first, "worker").await;
    let terminal = started["terminal"].clone();
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&pair.first, &launch);
    prove_codex(core, &terminal, &launch, false).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer: core.owner().await,
    };
    allow(owner, &role, "ade", &["reset"], 0).await;
    role
}

async fn codex_meets_limit(core: &Core, owner: &mut Client, pair: &Pair, role: &Role) {
    // Codex's own record of a turn that ended at the limit.
    let limit = json!({"message": "Fixture limit", "codex_error_info": "usage_limit_exceeded"});
    for (event, error, state) in [
        ("task_started", Value::Null, "running"),
        ("task_complete", limit, "at_limit"),
    ] {
        let name = format!("rollout-2026-12-18T00-00-00-{}.jsonl", role.launch.session);
        let path = pair.first.home.join("sessions/2026/12/18").join(name);
        let row = json!({"type": "event_msg", "timestamp": timestamp(now()),
            "payload": {"type": event, "turn_id": "turn", "error": error}});
        let mut record = fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
        wait(state, || (role.state(core) == state).then_some(())).await;
    }
    // The core looks at the tab's processes once a second.
    let until = Instant::now() + BOUND;
    while adapter(core, &role.terminal).unwrap()["turn"]["end"]["processes"] != "nothing" {
        if Instant::now() >= until {
            let when = "the turn's end says nothing of its processes";
            print_seen(core, owner, pair, role, when).await;
            panic!("{when}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_right_press_before_the_limit_holds_the_codex_restart_back() {
    let core = looks_often("");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let pair = Pair {
        project: core.project("team"),
        first: Account::create_codex(&mut owner, "first").await,
        second: Account::create_codex(&mut owner, "second").await,
    };
    let role = codex_reset_with(&core, &mut owner, &pair, &launches, |role| {
        types(&core, role, b"\x1b[<2;7;9M");
    })
    .await;
    held_back(&core, &mut owner, &pair, &role, "unsent").await;
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_settled_message_after_a_right_press_allows_the_codex_restart() {
    use super::super::dispatch_wake::terminal_call;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::io::Write as _;

    let core = looks_often("");
    let launches = fake_codex_with(
        &core,
        |_, _| {},
        RebootCodexProcesses::observe(&core).on_launch(),
    );
    let mut owner = core.owner().await;
    let pair = Pair {
        project: core.project("team"),
        first: Account::create_codex(&mut owner, "first").await,
        second: Account::create_codex(&mut owner, "second").await,
    };
    let role = codex_before_limit(&core, &mut owner, &pair, &launches).await;
    let mut window = core.owner().await;
    let attached = terminal_call(
        &mut window,
        "terminal.attach",
        json!({"terminal_id":role.terminal["id"],"mode":"control"}),
    )
    .await;
    let press_and_release = b"\x1b[<2;7;9M\x1b[<2;7;9m";
    let message = "Run the check";
    for bytes in [press_and_release.as_slice(), message.as_bytes(), b"\r"] {
        let written = terminal_call(
            &mut window,
            "terminal.input",
            json!({"stream":attached["stream"],"expect_generation":1,"data":STANDARD.encode(bytes)}),
        )
        .await;
        assert_eq!(written["written"], bytes.len());
    }
    let after_enter = now();
    let turn_started = wait("the turn can be dated after Enter", || {
        let at = now();
        (at > after_enter).then_some(at)
    })
    .await;
    let rollout = pair.first.home.join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
        role.launch.session
    ));
    let turn = "prompt-after-right-press";
    let mut record = fs::OpenOptions::new().append(true).open(rollout).unwrap();
    for event in ["task_started", "task_complete"] {
        let row = json!({"type":"event_msg","timestamp":timestamp(turn_started),
            "payload":{"type":event,"turn_id":turn}});
        writeln!(record, "{row}").unwrap();
    }
    drop(record);
    let payload = json!({"type":"agent-turn-complete","thread-id":role.launch.session,
        "turn-id":turn,"input-messages":[message]});
    owner
        .send(&json!({"t":"ntf","op":"adapter.report","args":{
            "terminal_id":role.terminal["id"],"generation":1,"source":"codex_notify","event":null,
            "payload":payload,"truncated":false,"payload_bytes":payload.to_string().len(),
        }}))
        .await;
    wait("the rollout has put Codex back in waiting_input", || {
        let state = adapter(&core, &role.terminal)?;
        (state["binding"]["state"] == "waiting_input" && state["turn"]["end"]["at"] == turn_started)
            .then_some(())
    })
    .await;
    let idle = codex_wait(&mut owner, &role.terminal, json!(["turn_ended"])).await;
    assert_eq!(idle["met"][0]["condition"], "turn_ended");
    assert_eq!(idle["tabs"][0]["agent_state"], "waiting_input");

    codex_meets_limit(&core, &mut owner, &pair, &role).await;
    let again = codex_goes_on(&core, &pair, &launches).await;
    assert_eq!(again.session, role.launch.session);
    assert!(
        again
            .args
            .windows(2)
            .any(|args| args[0] == "resume" && args[1] == role.launch.session)
    );
    wait("the same terminal resumed as generation 2", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    assert_eq!(ended(&core, &role, 1).as_deref(), Some("core_stop"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standing_letter_checks_the_thread_in_an_adopted_codex_home() {
    for provider in ["openai", "local-ollama"] {
        let core = looks_often("");
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let pair = Pair {
            project: core.project("team"),
            first: Account::register(&core, &mut owner, "first", AccountClient::Codex, false).await,
            second: Account::create_codex(&mut owner, "second").await,
        };
        let role = codex_reset_with(&core, &mut owner, &pair, &launches, |role| {
            super::super::shared_codex_home::put_thread(
                &pair.first.home.join("state_5.sqlite"),
                &role.launch.session,
                provider,
            );
        })
        .await;
        if provider == "openai" {
            let next = launches
                .recv_timeout(BOUND)
                .expect("the standing letter went on with OpenAI");
            assert_eq!(next.session, role.launch.session);
            assert_eq!(
                next.env.get(OsStr::new("CODEX_HOME")),
                Some(pair.first.home.as_os_str())
            );
        } else {
            let until = Instant::now() + BOUND;
            loop {
                let held = waits(&mut owner, &pair, &role).await;
                assert!(
                    launches.try_recv().is_err(),
                    "the standing letter began a turn on an unverified payer: {held}"
                );
                if held["obstacle"] == "metered" {
                    assert_eq!(held["paid_elsewhere"], json!({"kind":"way"}), "{held}");
                    break;
                }
                assert!(Instant::now() < until, "no reason was reported: {held}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            held_back(&core, &mut owner, &pair, &role, "metered").await;
            assert!(lines(&core, &role).is_empty());
        }
    }
}

/// The same for Codex, whose key is a sign-in of its own name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_no_codex_agent_on_where_a_key_pays() {
    for method in ["apiKey", "amazonBedrock"] {
        a_codex_agent_stands_on(method).await;
    }
}

async fn a_codex_agent_stands_on(method: &str) {
    let core = looks_often("");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let pair = Pair {
        project: core.project("team"),
        first: Account::create_codex(&mut owner, "first").await,
        second: Account::create_codex(&mut owner, "second").await,
    };
    let key = || signed_in_with(&core, &pair.first, method);
    let role = codex_after_its_reset(&core, &mut owner, &pair, &launches, key).await;
    stands_on_a_key(&core, &mut owner, &pair, &role).await;
    assert!(launches.try_recv().is_err());
    // By the plan's own sign-in the same agent goes on.
    signed_in_with(&core, &pair.first, "chatgpt");
    room(&core, &pair, 0);
    let until = Instant::now() + BOUND;
    let again = loop {
        if let Ok(again) = launches.try_recv() {
            break again;
        }
        if Instant::now() >= until {
            print_seen(
                &core,
                &mut owner,
                &pair,
                &role,
                "nobody went on by the plan",
            )
            .await;
            panic!("the reset did not send the agent on by the plan's own sign-in");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    print_seen(
        &core,
        &mut owner,
        &pair,
        &role,
        "the agent goes on by the plan",
    )
    .await;
    assert_eq!(again.session, role.launch.session);
}

/// What the core learns only right before the restart.
#[derive(Clone, Copy, Debug)]
enum Told {
    /// The client names a key.
    Key,
    /// The project's own settings carry one, of which the client says nothing.
    ProjectKey,
    /// The client gives no answer.
    Nothing,
}

/// An agent whose reset is proved, and that only a hold on its account keeps from going on. The client
/// says nothing until then: its own answer would prove the reset from now, a minute too late.
async fn held_after_its_reset(core: &Core, owner: &mut Client, pair: &Pair, reset: i64) -> Role {
    let role = Role::limited(core, owner, pair, "worker").await;
    allow(owner, &role, "ade", &["reset"], 0).await;
    write_hold(&store(core), &pair.first.id, now() + 60 * MINUTE);
    has_room(core, pair, &role, reset).await;
    held_back(core, owner, pair, &role, "account_held").await;
    role
}

/// Event: an agent stands at its limit, the reset has passed and the reading of a minute ago shows
/// room. Meanwhile the person has signed the account in with a key outside adehq.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_with_room_restarts_no_agent_where_a_key_pays_by_now() {
    if !require_probe() {
        return;
    }
    for told in [Told::Key, Told::ProjectKey, Told::Nothing] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = held_after_its_reset(&core, &mut owner, &pair, now() - 30 * MINUTE).await;
        vendor.says(2, now() + 300 * MINUTE);
        let obstacle = match told {
            Told::Key => {
                *vendor.method.lock().unwrap() = Some("api_key");
                "metered"
            }
            Told::Nothing => {
                *vendor.method.lock().unwrap() = Some("silent");
                "sign_in_unanswered"
            }
            Told::ProjectKey => {
                let folder = core.root.path().join("team/.claude");
                fs::create_dir_all(&folder).unwrap();
                let settings = json!({"env": {"ANTHROPIC_API_KEY": "fixture"}});
                fs::write(folder.join("settings.json"), settings.to_string()).unwrap();
                "metered"
            }
        };
        println!("{told:?}: the agent stands, {obstacle}");
        write_hold(&store(&core), &pair.first.id, now() - 1);
        held_back(&core, &mut owner, &pair, &role, obstacle).await;
        assert!(lines(&core, &role).is_empty());
        assert_eq!(ended(&core, &role, 1), None);
    }
}

/// Event: the same on a plan of an organisation, whose numbers a session has told. Its client is asked
/// too right before the restart (docs/contracts/accounts.md 4.1).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_on_a_plan_whose_numbers_a_session_told_asks_who_pays() {
    if !require_probe() {
        return;
    }
    for (method, obstacle) in [
        ("api_key", Some("metered")),
        ("silent", Some("sign_in_unanswered")),
        ("claude.ai", None),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let reset = now() - 30 * MINUTE;
        let role = held_after_its_reset(&core, &mut owner, &pair, reset).await;
        super::super::paid_sign_in::on_a_plan_without_numbers(&core, &pair.first, true);
        *vendor.method.lock().unwrap() = Some(method);
        println!("the client says {method}");
        write_hold(&store(&core), &pair.first.id, now() - 1);
        let Some(obstacle) = obstacle else {
            restarted(&core, role, reset).await;
            continue;
        };
        two_looks(&core).await;
        let end = ended(&core, &role, 1);
        assert_eq!(end, None, "the reset sent the agent on: {method}");
        held_back(&core, &mut owner, &pair, &role, obstacle).await;
        assert!(lines(&core, &role).is_empty());
    }
}

/// Event: the same with the token of the person's own subscription. Where the settings name it, it
/// pays for the agent that is there as before, so the reset sends that agent on. Where only the
/// client names it, the agent stands, and its tab says that the payer is not known
/// (docs/contracts/accounts.md 1.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_an_agent_on_where_a_token_of_a_subscription_pays() {
    if !require_probe() {
        return;
    }
    for in_settings in [true, false] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let reset = now() - 30 * MINUTE;
        let role = held_after_its_reset(&core, &mut owner, &pair, reset).await;
        vendor.says(2, now() + 300 * MINUTE);
        *vendor.method.lock().unwrap() = Some("oauth_token");
        if in_settings {
            let settings = json!({"env": {"CLAUDE_CODE_OAUTH_TOKEN": "fixture"}});
            fs::write(pair.first.home.join("settings.json"), settings.to_string()).unwrap();
        }
        println!("a token, in the settings {in_settings}");
        write_hold(&store(&core), &pair.first.id, now() - 1);
        if !in_settings {
            let wait = held_back(&core, &mut owner, &pair, &role, "metered").await;
            assert_eq!(wait["paid_elsewhere"], json!({"kind": "way"}), "{wait}");
            assert!(lines(&core, &role).is_empty());
            assert_eq!(ended(&core, &role, 1), None);
            continue;
        }
        restarted(&core, role, reset).await;
    }
}

/// Event: Claude Code has been updated since the reading, and its sign-in has to be renewed. The bare
/// question of who is signed in can lose it, so the one about the limits goes first
/// (docs/contracts/accounts.md 1.5, rule 3), and a key that is named after it starts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_asks_for_the_limits_first_and_not_only_where_a_key_pays() {
    if !require_probe() {
        return;
    }
    for method in ["claude.ai", "api_key"] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let reset = now() - 30 * MINUTE;
        let role = held_after_its_reset(&core, &mut owner, &pair, reset).await;
        vendor.says(2, now() + 300 * MINUTE);
        *vendor.method.lock().unwrap() = Some(method);
        // Room by the bound of a start, and too old to prove the sign-in.
        room(&core, &pair, 3 * MINUTE);
        core.service().accounts.proofs.age(3 * MINUTE);
        let (asked, told) = (vendor.asked(), vendor.status_after.lock().unwrap().len());
        write_hold(&store(&core), &pair.first.id, now() - 1);
        if method == "claude.ai" {
            restarted(&core, role, reset).await;
        } else {
            held_back(&core, &mut owner, &pair, &role, "metered").await;
        }
        let after = vendor.status_after.lock().unwrap()[told..].to_vec();
        println!("{method}: {asked} questions before, the status after {after:?}");
        assert!(!after.is_empty(), "nobody asked who pays");
        assert!(after.iter().all(|&after| after > asked), "{after:?}");
    }
}

/// Event: the same with Codex in the person's own folder, whose saved sessions adehq does not look
/// through. By the plan the agent goes on; with a key that only Codex knows nobody does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_an_agent_in_the_persons_codex_folder_on_but_not_where_a_key_pays() {
    for key in [true, false] {
        let core = looks_often("");
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let codex = AccountClient::Codex;
        let pair = Pair {
            project: core.project("team"),
            first: Account::register(&core, &mut owner, "first", codex, false).await,
            second: Account::register(&core, &mut owner, "second", codex, false).await,
        };
        let signs_in = || {
            if key {
                fs::write(pair.first.home.join(SIGNED_IN_WITH), "apiKey").unwrap();
            }
        };
        let role = codex_after_its_reset(&core, &mut owner, &pair, &launches, signs_in).await;
        if key {
            held_back(&core, &mut owner, &pair, &role, "metered").await;
            assert!(launches.try_recv().is_err());
        } else {
            let again = launches.recv_timeout(BOUND);
            if again.is_err() {
                print_seen(&core, &mut owner, &pair, &role, "nobody went on").await;
            }
            assert_eq!(again.unwrap().session, role.launch.session);
        }
    }
}

/// Room in the account's own answer, and a key pays: nothing starts, and the tab says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_sends_no_agent_on_where_a_key_pays() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    signed_in_with(&core, &pair.first, "api_key");
    answers_with_room(&core, &pair).await;
    let row = held_back(&core, &mut owner, &pair, &role, "metered").await;
    assert_eq!(row["by_room"], true, "{row}");
    assert!(lines(&core, &role).is_empty());
    assert_eq!(ended(&core, &role, 1), None);
}

/// The account answers with room, and adehq restarts the Codex role. Codex may have answered so by
/// itself already: the proof is aged until the restart is there.
async fn codex_goes_on(
    core: &Core,
    pair: &Pair,
    launches: &std::sync::mpsc::Receiver<Launch>,
) -> Launch {
    two_looks(core).await;
    five_hour(core, &pair.first, (20, now() + 300 * MINUTE), now());
    let until = Instant::now() + BOUND;
    loop {
        two_looks(core).await;
        core.service().pty.age_reset_proofs(MINUTE + 1000);
        two_looks(core).await;
        if let Ok(again) = launches.try_recv() {
            return again;
        }
        assert!(Instant::now() < until, "nobody went on for room");
    }
}

/// Codex keeps the end of its last turn only, and at the next limit that is the cut one. A turn
/// that was done before it lifts the mark all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_done_codex_turn_lifts_the_mark_past_the_cut_one() {
    let core = looks_often("");
    let launches = fake_codex_with(
        &core,
        |_, _| {},
        RebootCodexProcesses::observe(&core).on_launch(),
    );
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair {
        project: core.project("team"),
        first: Account::create_codex(&mut owner, "first").await,
        second: Account::create_codex(&mut owner, "second").await,
    };
    for account in [&pair.first, &pair.second] {
        account.catalogue(&["gpt-6.2-sol"]);
        super::super::paid_sign_in::trust_hooks(&core, account);
        account.reading(&core, 20, now() + 60 * MINUTE);
    }
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let started = start_codex(&mut owner, &pair.project, &pair.first, "worker").await;
    let terminal = started["terminal"].clone();
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&pair.first, &launch);
    prove_codex(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer: core.owner().await,
    };
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let name = format!("rollout-2026-12-18T00-00-00-{}.jsonl", role.launch.session);
    let rollout = pair.first.home.join("sessions/2026/12/18").join(name);
    // Turns in Codex's own record, written in one go: one for each error that closes it.
    let turns = |errors: &[Value]| {
        let row = |event: &str, error: &Value| {
            let payload = json!({"type": event, "turn_id": "turn", "error": error});
            json!({"type": "event_msg", "timestamp": timestamp(now()), "payload": payload})
        };
        let mut record = fs::OpenOptions::new().append(true).open(&rollout).unwrap();
        let mut rows = String::new();
        for error in errors {
            let started = row("task_started", &Value::Null);
            rows.push_str(&format!("{started}\n{}\n", row("task_complete", error)));
        }
        std::io::Write::write_all(&mut record, rows.as_bytes()).unwrap();
    };
    // The limit cut the last turn, and the core has looked at the tab's processes since.
    let stands = |role: &Role| -> Option<()> {
        let seen = adapter(&core, &role.terminal)?;
        let cut = seen["binding"]["state"] == "at_limit";
        (cut && seen["turn"]["end"]["processes"] == "nothing").then_some(())
    };
    let limit = json!({"message": "Fixture limit", "codex_error_info": "usage_limit_exceeded"});
    turns(std::slice::from_ref(&limit));
    wait("the first limit", || stands(&role)).await;
    let again = codex_goes_on(&core, &pair, &launches).await;
    assert_eq!(again.session, role.launch.session);
    role.terminal = json!({"id": role.terminal["id"], "generation": 2});
    prove_codex(&core, &role.terminal, &again, true).await;
    // A turn that was done, and the next one, which the limit cut.
    turns(&[Value::Null, limit]);
    wait("the second limit", || stands(&role)).await;
    let once_more = codex_goes_on(&core, &pair, &launches).await;
    assert_eq!(once_more.session, role.launch.session);
}

/// adehq restarted the role for room: the row of its line has no reset.
fn restarted_for_room(core: &Core, role: Role) -> Role {
    let before = role.terminal["generation"].as_i64().unwrap();
    untyped(&role);
    let role = goes_on_as(core, role, before + 1);
    assert_eq!(ended(core, &role, before).as_deref(), Some("core_stop"));
    let told: (String, String, Option<i64>) = core
        .db()
        .query_row(
            "SELECT source, reason, due_at FROM recovery_history
             WHERE role_id = ?1 AND to_generation = ?2 AND kind = 'continuation'
             ORDER BY seq LIMIT 1",
            params![role.id.as_str(), before + 1],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(told, ("core".into(), "sent".into(), None));
    role
}

/// A role in a terminal that adehq restarted for room and that met its limit again. adehq does not
/// go on for the room that the account shows then.
async fn refused_after_room(core: &Core, owner: &mut Client, pair: &Pair) -> Role {
    let role = Role::limited(core, owner, pair, "worker").await;
    allow(owner, &role, "ade", &["reset"], 0).await;
    answers_with_room(core, pair).await;
    let role = restarted_for_room(core, role);
    let role = limited_again(core, role).await;
    answers_with_room(core, pair).await;
    let row = held_back(core, owner, pair, &role, "limit_refused_again").await;
    assert_eq!(row["by_room"], true, "{row}");
    role
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_is_gone_on_for_once_until_a_turn_ends_well() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = refused_after_room(&core, &mut owner, &pair).await;
    ends_a_turn_well(&core, &mut role).await;
    meets_its_limit(&core, &mut role).await;
    answers_with_room(&core, &pair).await;
    restarted_for_room(&core, role);
}

/// A used-up window in the account's own answer and room in a later one are a new end of the
/// limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_window_and_later_room_give_one_go_more() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = refused_after_room(&core, &mut owner, &pair).await;
    let reset = now() + 300 * MINUTE;
    five_hour(&core, &pair.first, (100, reset), now());
    two_looks(&core).await;
    assert_no_launch(&core);
    five_hour(&core, &pair.first, (60, reset), now());
    restarted_for_room(&core, role);
}

/// After a refused go a used-up window in the account's own answer is waited out: at its reset
/// the core asks by itself, and the room it reads there gives the one go more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reset_of_a_window_used_up_after_a_refused_go_is_asked_about() {
    if !require_probe() {
        return;
    }
    let often = looks_often("reading_min_interval_ms = 1\n");
    let (core, vendor, mut owner, pair) = with_pair(often).await;
    let role = refused_after_room(&core, &mut owner, &pair).await;
    vendor.says(60, now() + 300 * MINUTE);
    five_hour(&core, &pair.first, (100, now() + 3000), now());
    let asked = vendor.asked_of(&pair.first);
    two_looks(&core).await;
    assert_eq!(vendor.asked_of(&pair.first), asked);
    assert_no_launch(&core);
    restarted_for_room(&core, role);
}

/// An answer that ends nothing, here a window above the move bound whose reset has passed, is
/// asked for again, and room in a later answer ends the limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_proves_nothing_is_asked_for_again() {
    if !require_probe() {
        return;
    }
    let often = looks_often("reading_min_interval_ms = 1\n");
    let (core, vendor, mut owner, pair) = with_pair(often).await;
    vendor.says(95, now() - MINUTE);
    let _role = Role::limited(&core, &mut owner, &pair, "worker").await;
    wait("the question at the limit", || {
        (vendor.asked_of(&pair.first) > 0).then_some(())
    })
    .await;
    two_looks(&core).await;
    let proved = traced(&core, PROVED);
    vendor.says(60, now() + 300 * MINUTE);
    core.service().pty.age_reset_asks(2 * MINUTE);
    wait("the proof", || {
        (traced(&core, PROVED) > proved).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_keeps_the_go_for_room_back_is_named() {
    if !require_probe() {
        return;
    }
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    answers_with_room(&core, &pair).await;
    let row = held_back(&core, &mut owner, &pair, &role, "off").await;
    assert_eq!(row["by_room"], true, "{row}");

    write_hold(&store(&core), &pair.first.id, now() + 60 * MINUTE);
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    held_back(&core, &mut owner, &pair, &role, "account_held").await;

    // The project takes half of the five hours there, and 60% are used.
    let capped = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &capped, &[], false);
    write_hold(&store(&core), &pair.first.id, now() - 1);
    held_back(&core, &mut owner, &pair, &role, "gate").await;

    core.pause_project(&pair.project);
    let open = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &open, &[], false);
    let row = held_back(&core, &mut owner, &pair, &role, "paused").await;
    assert_eq!(row["by_room"], true, "{row}");
    assert!(lines(&core, &role).is_empty());
}
