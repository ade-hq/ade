//! A role in adehq's dialogue that is down when its Claude Code is not on the computer: an update
//! of adehq brought another version (docs/contracts/adapters.md 13.6). Nothing else fetches it, so
//! the start that is due does.
use super::super::{choice::nearly_used, keep_model::window_ends, team_dialogue::dialogue_pin};
use super::*;
use crate::{pty::tests_hook::Gate, runtime_packages};

fn installed(core: &Core) -> Option<PathBuf> {
    let packages = runtime_packages::Store::new(&core.service().platform);
    packages.cached_npm(&dialogue_pin().unwrap()).ok()
}

/// adehq starts again on a computer that can take a package, and is ready.
async fn updated(core: &mut Core) {
    core.roomy_disk = true;
    core.restart();
    core.owner().await;
}

/// The package is gone, and the registry has it for one download.
async fn package_is_gone(core: &Core) {
    fs::remove_file(installed(core).unwrap()).unwrap();
    assert_eq!(installed(core), None);
    let registry = runtime_packages::tests::serve_npm_fixture(&dialogue_pin().unwrap()).await;
    core.service().claude_test_registry.set(registry).unwrap();
}

/// npm takes each request and drops it. Counts them.
fn npm_is_away(core: &Core) -> Arc<AtomicUsize> {
    let npm = TcpListener::bind("127.0.0.1:0").unwrap();
    let registry = format!("http://{}/", npm.local_addr().unwrap());
    let registry = registry.parse().unwrap();
    core.service().claude_test_registry.set(registry).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    thread::spawn(move || {
        for request in npm.incoming() {
            count.fetch_add(1, Ordering::SeqCst);
            drop(request);
        }
    });
    asked
}

/// A third account of Claude Code with room.
async fn third_account(core: &Core, owner: &mut Client) -> Account {
    let third = Account::register(core, owner, "third", AccountClient::ClaudeCode, false).await;
    under_lock(core, || third.reading(core, 20, now() + 60 * MINUTE));
    third
}

/// The start has fetched the package and is held at this gate. A package gets a folder of its own
/// each time, so only now is it known where the fixture's Claude has to be.
fn fetched(core: &Core, dialogue: &Arc<Dialogue>, gate: &Gate) {
    let held = gate.parks_within(BOUND);
    let program = installed(core);
    if let Some(program) = &program {
        dialogue.runs_from(core, program.clone(), dialogue_pin().unwrap().version);
    }
    // Before anything can fail: the core cannot stop while the start is held.
    gate.open();
    assert!(program.is_some(), "nobody fetched Claude Code");
    assert!(held, "waiting for the start");
}

/// The same session goes on in the dialogue as the next generation of the tab, on this account.
async fn goes_on(
    core: &Core,
    dialogue: &Dialogue,
    account: &Account,
    (terminal, before): (&Value, &Launch),
) {
    let next = dialogue.launch();
    assert_resume(&next, account, before);
    let terminal = json!({"id": terminal["id"], "generation": 2});
    let _peer = verified_claude(core, &terminal, &next, true).await;
    assert!(terminal_generation(core, &terminal, 2).is_some());
}

/// A role that went down at its limit with the old core, and the recovery of the new one waits for
/// the end of that limit.
struct Down {
    core: Core,
    pair: Pair,
    dialogue: Arc<Dialogue>,
    role: String,
    terminal: Value,
    launch: Launch,
}

async fn down_at_its_limit() -> Option<Down> {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let dialogue = Dialogue::install(&core).await?;
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    under_lock(&core, || {
        pair.first.reading(&core, 100, now() + 60 * MINUTE);
    });
    let Role {
        id,
        terminal,
        launch,
        peer,
    } = role;
    drop((peer, owner));
    updated(&mut core).await;
    let role = id.as_str().unwrap().to_owned();
    wait("the recovery to wait for the limit", || {
        let reason: Option<String> = core
            .db()
            .query_row(
                "SELECT wait_reason FROM recovery_episodes
                 WHERE role_id = ?1 AND state = 'waiting'",
                [&role],
                |row| row.get(0),
            )
            .ok()?;
        (reason.as_deref() == Some("limit")).then_some(())
    })
    .await;
    Some(Down {
        core,
        pair,
        dialogue,
        role,
        terminal,
        launch,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_fetches_the_claude_that_is_not_there() {
    let Some(down) = down_at_its_limit().await else {
        return;
    };
    let (core, first) = (&down.core, &down.pair.first);
    package_is_gone(core).await;
    let start = core.service().pty.park_attempt_of(&down.role);
    under_lock(core, || first.reading(core, 20, now() + 60 * MINUTE));
    fetched(core, &down.dialogue, &start);
    let role = (&down.terminal, &down.launch);
    goes_on(core, &down.dialogue, first, role).await;
}

/// Event: the role's own account is still used up, and the project moves its agents by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_another_account_fetches_the_claude_that_is_not_there() {
    let Some(down) = down_at_its_limit().await else {
        return;
    };
    let (core, pair) = (&down.core, &down.pair);
    package_is_gone(core).await;
    let terminal = down.terminal["id"].as_str().unwrap();
    let start = core.service().pty.park_restart_of(terminal);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(core, &pair.project, &accounts, &[], true);
    // A newer reading wakes the wait.
    under_lock(core, || {
        pair.first.reading(core, 100, now() + 60 * MINUTE);
    });
    fetched(core, &down.dialogue, &start);
    let role = (&down.terminal, &down.launch);
    goes_on(core, &down.dialogue, &pair.second, role).await;
}

/// Event: npm does not answer, and two other accounts have room. They run the same package, and
/// the recoveries of other roles wait for this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_asks_npm_once_for_all_accounts() {
    let Some(down) = down_at_its_limit().await else {
        return;
    };
    let (core, pair) = (&down.core, &down.pair);
    let third = third_account(core, &mut core.owner().await).await;
    fs::remove_file(installed(core).unwrap()).unwrap();
    let asked = npm_is_away(core);
    let looked = core.service().pty.park_attempt_of(&down.role);
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    plan(core, &pair.project, &accounts, &[], true);
    under_lock(core, || {
        pair.first.reading(core, 100, now() + 60 * MINUTE);
    });
    let held = looked.parks_within(BOUND);
    let requests = asked.load(Ordering::SeqCst);
    looked.open();
    assert!(held, "waiting for the end of the attempt");
    assert_eq!(requests, 1);
}

/// An agent in the dialogue on the first account, idle in a verified session, in a project that
/// moves its agents by itself.
async fn idle_agent(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
) -> (Value, Launch, Client) {
    core.service().pty.test_queue_turn_gates();
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(core, &pair.project, &accounts, &[], true);
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let launch = dialogue.launch();
    let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
    idle(core, &mut peer, &started["terminal"], &launch).await;
    (started, launch, peer)
}

/// Moves the end of the reserve that the stopped agent's tab waits for. False without such a wait.
fn reserve_ends(core: &Core, terminal: &Value, from: i64, to: i64) -> bool {
    let changed = core.db().execute(
        "UPDATE account_move_blocks SET skipped = replace(skipped, ?2, ?3)
         WHERE terminal_id = ?1 AND cleared_at IS NULL AND instr(skipped, ?2) > 0",
        params![terminal["id"].as_str(), timestamp(from), timestamp(to)],
    );
    changed.unwrap() == 1
}

/// Event: adehq stopped the agent at its limit while the other account kept its reserve, and that
/// one has room again after the update.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_a_stopped_agent_fetches_the_claude_that_is_not_there() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let (started, launch, peer) = idle_agent(&core, &mut owner, &pair, &dialogue).await;
    let terminal = started["terminal"].clone();
    // The person's ceiling stops the agent here: the full window alone would not.
    let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
    assert_eq!(core.db().execute(bound, [&pair.first.id]).unwrap(), 1);
    let reserved = now() + 120 * MINUTE;
    under_lock(&core, || {
        nearly_used(&core, &pair.second, 94, reserved);
        pair.first.reading(&core, 100, now() + 180 * MINUTE);
    });
    check_gates(&core, &pair.project);
    wait("the stopped agent to wait for the reserve", || {
        under_lock(&core, || reserve_ends(&core, &terminal, reserved, reserved)).then_some(())
    })
    .await;
    assert!(terminal_generation(&core, &terminal, 1).is_none());

    drop((peer, owner));
    updated(&mut core).await;
    package_is_gone(&core).await;
    let id = terminal["id"].as_str().unwrap();
    let start = core.service().pty.park_restart_of(id);
    under_lock(&core, || {
        pair.second.reading(&core, 20, now() + 60 * MINUTE);
        assert!(reserve_ends(&core, &terminal, reserved, now() - 1));
    });
    fetched(&core, &dialogue, &start);
    goes_on(&core, &dialogue, &pair.second, (&terminal, &launch)).await;
    wait("the recorded end of the move", || {
        (move_states(&core, &terminal) == ["done"]).then_some(())
    })
    .await;
}

/// Event: the first account of an idle agent has room again, and npm does not answer. The way back
/// would stop the agent for a start that cannot come. At its limit it is stopped, and both other
/// accounts need the package.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_claude_cannot_be_fetched_stays_on_its_other_account() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let (started, launch, _peer) = idle_agent(&core, &mut owner, &pair, &dialogue).await;
    under_lock(&core, || {
        pair.first.reading(&core, 100, now() + 60 * MINUTE);
    });
    check_gates(&core, &pair.project);
    let away = dialogue.launch();
    assert_resume(&away, &pair.second, &launch);
    let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
    let mut peer = verified_claude(&core, &terminal, &away, true).await;
    wait("the move away to settle", || {
        (move_states(&core, &terminal) == ["done"]).then_some(())
    })
    .await;
    idle(&core, &mut peer, &terminal, &away).await;

    fs::remove_file(installed(&core).unwrap()).unwrap();
    let asked = npm_is_away(&core);
    under_lock(&core, || {
        window_ends(&core, &pair.first, &started, 1);
    });
    let runs = || terminal_generation(&core, &terminal, 2).is_some();
    wait("the way back to be tried", || {
        check_gates(&core, &pair.project);
        (asked.load(Ordering::SeqCst) > 0 || !runs()).then_some(())
    })
    .await;
    two_looks(&core).await;
    assert!(runs(), "the agent was stopped");
    assert_eq!(move_states(&core, &terminal), ["done"]);

    let third = third_account(&core, &mut owner).await;
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    let before = asked.load(Ordering::SeqCst);
    under_lock(&core, || {
        pair.second.reading(&core, 100, now() + 60 * MINUTE);
    });
    wait("the look at the other accounts to end", || {
        check_gates(&core, &pair.project);
        (traced(&core, "account.managed_successor_failed") > 0).then_some(())
    })
    .await;
    assert!(!runs());
    assert_eq!(asked.load(Ordering::SeqCst) - before, 1);
}
