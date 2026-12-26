//! A live agent on an account that cannot be asked: the time that Claude Code announced is the
//! proof for one try (docs/contracts/recovery.md, a role that stands at its limit).
use super::*;

/// Claude Code is never asked for the limits of an account with an organisation's settings.
fn silent(account: &Account) {
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
}

/// The limit at which the role stands named a time that has passed, nothing was read since, and
/// the client has had its own time to go on. Returns the announced time.
async fn passed(core: &Core, pair: &Pair, role: &Role) -> i64 {
    let reset = now() - 30 * MINUTE;
    silent(&pair.first);
    two_hours_ago(core, pair, &[role], reset);
    two_looks(core).await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    reset
}

/// Whether the tab says that adehq is trying to go on.
async fn trying(owner: &mut Client, pair: &Pair, role: &Role) -> bool {
    let listed = owner
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["limit_try"] == true
}

async fn says_it_tries(owner: &mut Client, pair: &Pair, role: &Role) {
    let until = Instant::now() + BOUND;
    while !trying(owner, pair, role).await {
        assert!(Instant::now() < until, "waiting for the try");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The agent stands as it stood, and the wait at its limit says what keeps the try back.
async fn held(core: &Core, owner: &mut Client, pair: &Pair, role: &Role, obstacle: &str) {
    let until = Instant::now() + BOUND;
    loop {
        let wait = waits(owner, pair, role).await;
        if wait["reason"] == "limit" && wait["obstacle"] == obstacle {
            break;
        }
        assert!(Instant::now() < until, "waiting for {obstacle}: {wait}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    two_looks(core).await;
    let wait = waits(owner, pair, role).await;
    assert_eq!(wait["obstacle"], obstacle, "{wait}");
    assert!(!trying(owner, pair, role).await, "{obstacle}");
    assert_eq!(role.state(core), "at_limit", "{obstacle}");
    assert_no_launch(core);
}

/// The next generation, once its session is shown.
async fn shown(core: &Core, mut role: Role) -> Role {
    role.peer = verified_claude(core, &role.terminal, &role.launch, true).await;
    role
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_announced_time_gives_one_try_and_the_row_says_it() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = passed(&core, &pair, &role).await;
    let role = restarted(&core, role, reset).await;
    says_it_tries(&mut owner, &pair, &role).await;
    assert!(waits(&mut owner, &pair, &role).await.is_null());
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    two_looks(&core).await;
    assert_no_launch(&core);
}

/// Each reason is shown alone. When the switch goes on, the try follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn while_something_holds_the_try_back_the_row_says_why() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let reset = passed(&core, &pair, &role).await;
    held(&core, &mut owner, &pair, &role, "off").await;
    assert!(lines(&core, &role).is_empty());
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    restarted(&core, role, reset).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_guard_of_a_proven_reset_holds_the_try_back() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    account(&core, &pair.first, "overage", Some("possible"));
    passed(&core, &pair, &role).await;
    held(&core, &mut owner, &pair, &role, "metered").await;

    write_hold(&store(&core), &pair.first.id, now() + 60 * MINUTE);
    account(&core, &pair.first, "overage", Some("none"));
    held(&core, &mut owner, &pair, &role, "account_held").await;

    let none = [(&pair.first, Some(0)), (&pair.second, None)];
    plan(&core, &pair.project, &none, &[], false);
    write_hold(&store(&core), &pair.first.id, now() - 1);
    held(&core, &mut owner, &pair, &role, "gate").await;

    types(&core, &role, b"h");
    held(&core, &mut owner, &pair, &role, "typed").await;
    assert!(lines(&core, &role).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsent_line_holds_the_try_back() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    types(&core, &role, b"and then");
    let terminal = role.terminal["id"].as_str().unwrap();
    core.service().pty.age_typing(terminal, 180 * MINUTE);
    passed(&core, &pair, &role).await;
    held(&core, &mut owner, &pair, &role, "unsent").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_try_follows_once_a_running_command_has_ended() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let commands = Commands::install(&mut core);
    let (role, _) = commands
        .limited(&core, &mut owner, &pair, "worker", ["build"])
        .await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = passed(&core, &pair, &role).await;
    held(&core, &mut owner, &pair, &role, "background").await;
    commands.built.store(true, Ordering::Release);
    let role = restarted(&core, role, reset).await;
    says_it_tries(&mut owner, &pair, &role).await;
}

/// Event: the client of the try is refused and names a new time. That is waited for, and once it
/// has passed there is one try again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_of_the_try_is_the_new_reading() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = passed(&core, &pair, &role).await;
    let role = restarted(&core, role, reset).await;
    let mut role = shown(&core, role).await;
    role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
        .await;
    role.reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the limit", || {
        (role.state(&core) == "at_limit").then_some(())
    })
    .await;
    let next = now() + 60 * MINUTE;
    five_hour(&core, &pair.first, (100, next), now());
    two_looks(&core).await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    assert_no_launch(&core);
    assert_eq!(awaited(&core, &role), Some((next, false)));
}

/// Event: Claude Code named no time for the limit. Nothing is guessed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_that_the_client_did_not_name_is_not_tried() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    silent(&pair.first);
    two_hours_ago(&core, &pair, &[&role], now() - 30 * MINUTE);
    under_lock(&core, || {
        let unnamed = "UPDATE account_readings
                       SET reading = json_remove(reading, '$.windows[0].resets_at')
                       WHERE account_id = ?1";
        let changed = core.db().execute(unnamed, [&pair.first.id]);
        assert_eq!(changed.unwrap(), 1);
    });
    two_looks(&core).await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    assert_eq!(awaited(&core, &role), None);
    assert!(!trying(&mut owner, &pair, &role).await);
    assert_no_launch(&core);
}

/// Event: the line of a dialogue's try is on its way when the core stops. The announced time gives
/// no second one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_is_not_made_again_after_the_core_started_again() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset", "reboot"], 0).await;
    dialogue.deaf.store(true, Ordering::SeqCst);
    passed(&core, &pair, &role).await;
    decided(&core, &role, &["sent"]).await;
    wait("the line", || (dialogue.told() == 1).then_some(())).await;
    says_it_tries(&mut owner, &pair, &role).await;

    drop(role.peer);
    drop(owner);
    core.restart();
    let _owner = core.owner().await;
    for pause in [0, 3, 8] {
        tokio::time::sleep(Duration::from_secs(pause)).await;
        let db = core.db();
        for sql in [
            "SELECT 'episode ' || state || ' reason=' || coalesce(reason, '-') || ' wait=' ||
             coalesce(wait_reason, '-') || ' attempts=' || attempts || ' due=' ||
             coalesce(due_at, '-') || ' closed=' || (closed_at IS NOT NULL)
             FROM recovery_episodes ORDER BY rowid",
            "SELECT 'generation ' || n || ' end=' || coalesce(end_reason, '-') FROM generations
             ORDER BY rowid",
        ] {
            let mut statement = db.prepare(sql).unwrap();
            let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
            for row in rows {
                eprintln!("PROBE after {pause}: {}", row.unwrap());
            }
        }
        drop(db);
        eprintln!(
            "PROBE after {pause}: role {} told {} decided {:?}",
            role.state(&core),
            dialogue.told(),
            reasons(&core, &role)
        );
    }
    let launch = dialogue.launch();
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
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    assert_eq!(dialogue.told(), 1);
}
