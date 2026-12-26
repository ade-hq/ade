//! A live agent on an account that cannot be asked: the time that Claude Code announced is the
//! proof for one try (docs/contracts/recovery.md, a role that stands at its limit).
use super::*;

/// Claude Code is never asked for the limits of an account with an organisation's settings.
fn silent(account: &Account) {
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
}

/// A connection that knows the wait for a try that failed, as the app's window does. The core leaves
/// that reason out for any other.
async fn window(core: &Core) -> Client {
    drop(core.owner().await);
    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["try_failed_wait"])
        .collect();
    let (window, welcome) = core.hello(core.owner_pid, None, &features).await;
    let agreed = welcome["features"].as_array().unwrap();
    assert!(agreed.contains(&json!("try_failed_wait")), "{welcome}");
    window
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

/// The agent began long before the limit that it met, as in life: a start after the announced
/// time would itself be the try on it. Its account is older still: a generation from before its
/// account has no profile, and its session cannot be resumed.
fn began_before_its_limit(core: &Core, role: &Role) {
    under_lock(core, || {
        let added = "UPDATE accounts SET created_at = ?1";
        let ago = [now() - 240 * MINUTE];
        assert!(core.db().execute(added, ago).unwrap() > 0);
        let began = "UPDATE generations SET started_at = ?2 WHERE terminal_id = ?1";
        let at = params![role.terminal["id"].as_str(), now() - 180 * MINUTE];
        assert_eq!(core.db().execute(began, at).unwrap(), 1);
    });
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
    // As two_hours_ago, with the time taken out before the lock is given up: a look between the two
    // writes would take the time in.
    under_lock(&core, || {
        let since = "UPDATE generations
                     SET launch = json_set(launch, '$.adapter.binding.state_since', ?2)
                     WHERE terminal_id = ?1";
        let at = params![
            role.terminal["id"].as_str(),
            timestamp(now() - 120 * MINUTE)
        ];
        assert_eq!(core.db().execute(since, at).unwrap(), 1);
        let (reset, read) = (now() - 30 * MINUTE, now() - 110 * MINUTE);
        pair.first.reading_at(&core, 100, reset, read);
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

/// Signs the account in by `method`, as Claude Code tells it: through its answer to `auth status`.
async fn signs_in(vendor: &Vendor, owner: &mut Client, account: &Account, method: &'static str) {
    *vendor.method.lock().unwrap() = Some(method);
    let asked = json!({"account_id": account.id});
    ok(&owner.req("account.check_sign_in", asked).await);
}

/// What the account that the role stands on is: its kind, its overage and its sign-in method.
fn paid_as(core: &Core, account: &Account) -> (String, String, String) {
    let asked = "SELECT kind, overage, json_extract(sign_in, '$.method')
                 FROM accounts WHERE id = ?1";
    let found: (String, String, String) = core
        .db()
        .query_row(asked, [&account.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    eprintln!("ran: stands on {}: {found:?}", account.id);
    found
}

/// A key or a token in an account that is stored as a subscription with no overage: no time starts
/// it. The agent stands at its limit as before, with nothing tried and nothing counted. The plan's
/// own sign-in beside them is tried.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_plans_own_sign_in_is_tried_by_the_time() {
    for method in ["claude.ai", "api_key", "oauth_token"] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = Role::limited(&core, &mut owner, &pair, "worker").await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        account(&core, &pair.first, "overage", Some("none"));
        // A folder that is never asked has `auth status` alone to tell its sign-in.
        silent(&pair.first);
        signs_in(&vendor, &mut owner, &pair.first, method).await;
        let reset = passed(&core, &pair, &role).await;
        let stands = paid_as(&core, &pair.first);
        let expected = ("subscription".into(), "none".into(), method.into());
        assert_eq!(stands, expected);
        if method == "claude.ai" {
            let role = restarted(&core, role, reset).await;
            says_it_tries(&mut owner, &pair, &role).await;
        } else {
            two_looks(&core).await;
            two_looks(&core).await;
            let wait = waits(&mut owner, &pair, &role).await;
            eprintln!("ran: {method} waits for {}", wait["reason"]);
            assert_eq!(role.state(&core), "at_limit", "{method}");
            assert!(!trying(&mut owner, &pair, &role).await, "{method}");
            assert!(lines(&core, &role).is_empty(), "{method}");
            assert_eq!(traced(&core, PROVED), 0, "{method}");
            assert_no_launch(&core);
        }
    }
}

/// Event: the announced time has passed while a hold kept the try back, and the account is signed
/// in differently when the hold ends. The time proves nothing of it any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_that_changes_after_the_time_gets_no_try() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    account(&core, &pair.first, "overage", Some("none"));
    write_hold(&store(&core), &pair.first.id, now() + 60 * MINUTE);
    passed(&core, &pair, &role).await;
    held(&core, &mut owner, &pair, &role, "account_held").await;
    under_lock(&core, || {
        let untold = "UPDATE accounts SET sign_in = json_remove(sign_in, '$.method')
                      WHERE id = ?1";
        assert_eq!(core.db().execute(untold, [&pair.first.id]).unwrap(), 1);
    });
    write_hold(&store(&core), &pair.first.id, now() - 1);
    two_looks(&core).await;
    two_looks(&core).await;
    let wait = waits(&mut owner, &pair, &role).await;
    assert_eq!(wait["obstacle"], Value::Null, "{wait}");
    assert!(!trying(&mut owner, &pair, &role).await);
    assert!(lines(&core, &role).is_empty());
    assert_eq!(role.state(&core), "at_limit");
    assert_no_launch(&core);
}

/// The running generation stands at a limit, two hours old, that names `reset`.
fn limit_names(core: &Core, pair: &Pair, role: &Role, reset: i64) {
    under_lock(core, || {
        let since = "UPDATE generations
                     SET launch = json_set(launch, '$.adapter.binding.state_since', ?3)
                     WHERE terminal_id = ?1 AND n = ?2";
        let at = params![
            role.terminal["id"].as_str(),
            role.terminal["generation"].as_i64(),
            timestamp(now() - 120 * MINUTE)
        ];
        assert_eq!(core.db().execute(since, at).unwrap(), 1);
        pair.first
            .reading_at(core, 100, reset, now() - 110 * MINUTE);
    });
}

/// Event: the agent that was tried stands at its limit again, and the limit names the same time.
/// That time has had its try. A time that is announced after that try has one of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_announced_time_gives_one_try_and_a_later_one_its_own() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let reset = passed(&core, &pair, &role).await;
    let role = restarted(&core, role, reset).await;
    let role = limited_again(&core, role).await;
    limit_names(&core, &pair, &role, reset);
    two_looks(&core).await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    two_looks(&core).await;
    assert_no_launch(&core);
    // As if that try had been made just after its time: the next one is later than both.
    let next = reset + 10 * MINUTE;
    under_lock(&core, || {
        let moved = "UPDATE recovery_history SET at = ?2 WHERE role_id = ?1";
        let at = params![role.id.as_str(), reset + MINUTE];
        assert!(core.db().execute(moved, at).unwrap() > 0);
    });
    limit_names(&core, &pair, &role, next);
    two_looks(&core).await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    restarted(&core, role, next).await;
}

/// Event: the core stops while such an agent stands at its limit. The new core starts nothing on a
/// key or a token either, though the announced time has passed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_core_starts_no_key_by_the_time() {
    for method in ["api_key", "oauth_token"] {
        let (mut core, vendor, mut owner, pair) = fixture().await;
        let role = Role::limited(&core, &mut owner, &pair, "worker").await;
        allow(&mut owner, &role, "ade", &["reset", "reboot"], 0).await;
        account(&core, &pair.first, "overage", Some("none"));
        silent(&pair.first);
        signs_in(&vendor, &mut owner, &pair.first, method).await;
        began_before_its_limit(&core, &role);
        two_hours_ago(&core, &pair, &[&role], now() - 30 * MINUTE);
        let stands = paid_as(&core, &pair.first);
        let expected = ("subscription".into(), "none".into(), method.into());
        assert_eq!(stands, expected);

        drop(owner);
        let since = now();
        core.restart();
        // A stopped agent says nothing in its tab while it waits, so the recovery's history is asked.
        // The episode's `checked_at` is the time of the account's last change, not of the look.
        let judged = "SELECT kind, reason FROM recovery_history
                      WHERE at >= ?1 AND (kind = 'waiting' OR reason = 'billing_route')";
        let row = wait("the judgement", || {
            let asked = core.db().query_row(judged, [since], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            });
            asked.ok()
        })
        .await;
        two_looks(&core).await;
        two_looks(&core).await;
        eprintln!("ran: {method} after a restart, the recovery is {row:?}");
        assert!(terminal_generation(&core, &role.terminal, 2).is_none());
    }
}

/// Event: the announced time passes, and the account's reading shows room only later. The time
/// proved nothing, so that reading does, and only then does the row say that the limit has reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_after_the_announced_time_proves_the_reset() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    passed(&core, &pair, &role).await;
    // With the recovery off nothing is tried, and nothing says that the limit has reset.
    held(&core, &mut owner, &pair, &role, "off").await;
    assert_eq!(traced(&core, PROVED), 0);
    five_hour(&core, &pair.first, (2, now() + 300 * MINUTE), now());
    waits_for(&mut owner, &pair, &role, "limit_reset").await;
    assert_eq!(traced(&core, PROVED), 1);
    assert_no_launch(&core);
}

/// Event: the line of a dialogue's try is on its way when the core stops. The announced time gives
/// no second one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_is_not_made_again_after_the_core_started_again() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        eprintln!("NOTHING RAN: this system has no dialogue package of Claude Code to run");
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset", "reboot"], 0).await;
    dialogue.deaf.store(true, Ordering::SeqCst);
    began_before_its_limit(&core, &role);
    passed(&core, &pair, &role).await;
    decided(&core, &role, &["sent"]).await;
    wait("the line", || (dialogue.told() == 1).then_some(())).await;
    says_it_tries(&mut owner, &pair, &role).await;

    drop(owner);
    core.restart();
    let mut owner = window(&core).await;
    // The try was made, and the announced time gives no second one, also to a new core: the agent
    // stays down and its tab asks the person to start it.
    waits_for(&mut owner, &pair, &role, "try_failed").await;
    two_looks(&core).await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    assert!(terminal_generation(&core, &role.terminal, 2).is_none());
    assert_eq!(dialogue.told(), 1);
}

/// Event: the core stops before the try is made. Nothing is used up: the new core makes the one try
/// by the announced time itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_was_not_made_is_left_to_the_new_core() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["reset", "reboot"], 0).await;
    silent(&pair.first);
    began_before_its_limit(&core, &role);
    two_hours_ago(&core, &pair, &[&role], now() - 30 * MINUTE);
    two_looks(&core).await;
    assert_no_launch(&core);

    drop(owner);
    core.restart();
    wait("the start", || {
        terminal_generation(&core, &role.terminal, 2)
    })
    .await;
    core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&core).await;
    two_looks(&core).await;
    assert!(terminal_generation(&core, &role.terminal, 3).is_none());
}
