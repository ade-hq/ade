//! The limits of an account cannot be asked: the reset that was announced for it is the proof that
//! it can be tried again (docs/contracts/recovery.md, "Limits and resets").
use super::*;
use crate::ipc::control::tests::account_plan::holds::{hold, lift};

mod asked;
mod status_line;
mod unnamed_token;
mod vendor_window;

/// The ways in which an account cannot be asked: an organisation's settings in its folder, on every
/// system, and Windows itself.
fn ways() -> &'static [bool] {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        &[true, false]
    } else {
        &[true]
    }
}

/// What an organisation's server sent last, in the account's folder: Claude Code is never asked for
/// its limits there.
fn of_an_organisation(account: &Account, settings: bool) {
    if settings {
        fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    }
}

/// A worker that adehq stopped at the project's share of the first account, with the recovery after
/// a reset on. The second account stays full beyond that reset.
async fn stopped_with_nowhere_to_go(settings: bool) -> (Core, Pair, Worker, i64) {
    stopped_with_nowhere_to_go_in(recovering(), settings).await
}

/// The same in this core.
async fn stopped_with_nowhere_to_go_in(core: Core, settings: bool) -> (Core, Pair, Worker, i64) {
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    of_an_organisation(&pair.first, settings);
    let reset = far_reset();
    under_lock(&core, || {
        pair.first.reading(&core, 60, reset);
        pair.second.reading(&core, 100, now() + 300 * MINUTE);
    });
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    plan(&core, &pair.project, &share, &[], true);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    // The recovery opens its episode in a pass of its own, after the stop, and the cases read it.
    wait("the episode that the recovery opens for the stop", || {
        let handle = core.service().store_handle().unwrap();
        let store = handle.lock().unwrap();
        let role = worker.started["role"]["id"].as_str().unwrap();
        store.open_episode(role).unwrap().map(|_| ())
    })
    .await;
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert_eq!(record["goes_on"], true, "{record}");
    assert_eq!(record["until"], json!(timestamp(reset)), "{record}");
    (core, pair, worker, reset)
}

/// A recovery that still watches a try when the case is done with it. With the watch of the other
/// cases a slow machine can end it first, and a later stop then opens an episode with no tries.
fn watching_long() -> Core {
    let config = RECOVERY.replace("recovery_watch_ms = 300", "recovery_watch_ms = 600000");
    Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("{config}move_confirm_ms = 5000\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

/// The one start that the announced time brought, on this account, and none after it.
async fn one_try(core: &Core, starts: &Starts, account: &Account) {
    wait("the try after the announced time", || {
        (written_off(core) == 1).then_some(())
    })
    .await;
    two_looks(core).await;
    assert_eq!(*starts.lock().unwrap(), [Some(account.home.clone())]);
}

/// Event: the announced reset passes and nobody can ask the account for its limits. The agent does
/// not wait for a reading: it is tried on that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_cannot_be_asked_takes_its_agent_back_after_the_announced_reset() {
    for &settings in ways() {
        let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
        past_reset(&core, reset, || {}).await;
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    }
}

/// Event: every try on the second account failed before the first one reset. The try that is left
/// is made once the announced time has passed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kept_try_is_made_after_the_announced_reset() {
    for &settings in ways() {
        let (core, pair, worker, reset, _) =
            tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
        of_an_organisation(&pair.first, settings);
        works_again(&core);
        past_reset(&core, reset, || {}).await;
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    }
}

/// Event: the same after a move whose client showed its session and ended before the move had
/// looked at it, when the account that was left holds another history of the session: the try goes
/// on there in a new session, with what the outgoing one has said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_try_after_the_announced_reset_can_go_on_in_a_new_session() {
    for &settings in ways() {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        let reset = far_reset();
        under_lock(&core, || {
            pair.first.reading(&core, 60, reset);
            pair.second.reading(&core, 10, now() + 300 * MINUTE);
        });
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        let share = [(&pair.first, Some(50)), (&pair.second, Some(50))];
        let terminal = worker.terminal["id"].as_str().unwrap();
        let gate = core.service().pty.park_check_of(terminal);
        plan(&core, &pair.project, &share, &[], true);
        check_gates(&core, &pair.project);
        // Each read takes one launch off the list, so the move's is read once.
        let moved = last_launch(&core);
        assert_resume(&moved, &pair.second, &worker.launch);
        assert!(
            gate.parks_within(BOUND),
            "the move has not come to its look"
        );
        let current = json!({"id": worker.terminal["id"], "generation": 2});
        let _peer = verified_claude(&core, &current, &moved, true).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first]);
        under_lock(&core, || {
            pair.second.reading(&core, 100, now() + 300 * MINUTE);
        });
        crate::pty::tests_hook::tree(&core.service().pty, terminal)
            .signal(ade_platform::Signal::Terminate)
            .unwrap();
        wait("the end of the client", || {
            (second_end(&core, &worker.terminal) == Some(Some("exited".into()))).then_some(())
        })
        .await;
        pack_git(&core, true);
        let session = format!("projects/team-fixture/{}.jsonl", worker.launch.session);
        fs::write(pair.first.home.join(session), b"another history\n").unwrap();
        gate.open();
        wait("the end of the move", || {
            (move_states(&core, &worker.terminal) == ["failed"]).then_some(())
        })
        .await;
        two_looks(&core).await;
        past_reset(&core, reset, || {}).await;
        let next = last_launch(&core);
        assert_home(&next, &pair.first);
        assert_ne!(next.session, worker.launch.session);
        assert!(!next.args.iter().any(|arg| arg == "--resume"));
    }
}

/// Who heard that a role was not brought back, with the words.
fn letters(core: &Core) -> Vec<String> {
    let db = core.db();
    let sql = "SELECT r.key || ': ' || m.text FROM messages m JOIN roles r ON r.id = m.to_role_id
               WHERE json_extract(m.notice, '$.event') = 'recovery_failed' ORDER BY m.id";
    let mut rows = db.prepare(sql).unwrap();
    rows.query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

const FAILED: &str = "lead: worker was not started again after the limit reset: the one try \
                      failed. A person has to start it.";

/// Event: the try fails for a worker that the lead started. The notice names the command that goes
/// on with it, and that command from the lead does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_notice_names_the_command_that_the_lead_may_send() {
    const COMMAND: &str = "lead: worker was not started again after the limit reset: the one try \
                           failed. To start it: `ade role relaunch worker --resume`.";
    for &settings in ways() {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (seated, lead_launch) = core
            .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
            .await;
        let mut lead = Lead::of(&core, &pair.project, &seated, &lead_launch).await;
        let (mut hand, _) = core.capability(&lead_launch).await;
        let first = json!({"project_id": pair.project,
            "role": {"key": "worker", "title": "worker"}, "client": "claude_code",
            "account_id": pair.first.id, "cwd": {"kind": "project"},
            "control": {"set": "worker"}});
        let answer = hand.mutation("agent.start", first, Uuid::now_v7()).await;
        let started = ok(&answer).clone();
        let launch = last_launch(&core);
        let work = lead.gives(&started).await;
        let terminal = started["terminal"].clone();
        counted(&launch);
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        recovers_after_a_reset(&mut owner, &started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        let reset = far_reset();
        under_lock(&core, || {
            pair.first.reading(&core, 60, reset);
            pair.second.reading(&core, 100, now() + 300 * MINUTE);
        });
        let share = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &share, &[], true);
        check_gates(&core, &pair.project);
        stopped(&core, &terminal).await;
        wait("the notice", || {
            (!work.told(&core).is_empty()).then_some(())
        })
        .await;
        let starts = ends_at_its_start(&core, Some(2));
        past_reset(&core, reset, || {}).await;
        one_try(&core, &starts, &pair.first).await;
        wait("the word that the try failed", || {
            (work.ended(&core)["try_failed"] == true).then_some(())
        })
        .await;
        two_looks(&core).await;
        assert_eq!(letters(&core), [COMMAND]);
        let listed = owner
            .req("terminal.list", json!({"project_id": pair.project}))
            .await;
        let tabs = ok(&listed)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]).unwrap();
        let again = json!({"role_id": started["role"]["id"],
            "expect_generation": tab["generation"], "session": "resume"});
        let answer = hand.mutation("agent.relaunch", again, Uuid::now_v7()).await;
        assert_eq!(answer["ok"], true, "{answer}");
        went_on(&mut owner, &pair, &terminal, &launch, &starts).await;
    }
}

/// The second start went on with the agent's own session on the first account.
async fn went_on(
    client: &mut Client,
    pair: &Pair,
    terminal: &Value,
    launch: &Launch,
    starts: &Starts,
) {
    let home = Some(pair.first.home.clone());
    // The answer of a start can come before its client has run.
    wait("the second start", || {
        (starts.lock().unwrap().len() >= 2).then_some(())
    })
    .await;
    assert_eq!(*starts.lock().unwrap(), [home.clone(), home]);
    let listed = client
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]);
    let agent = &tab.unwrap()["agent"];
    assert_eq!(agent["session_mode"], "resume", "{agent}");
    assert_eq!(agent["session"]["id"], launch.session, "{agent}");
}

/// The one try did not start and nothing was read since: the record of the stop says so.
async fn the_one_try_failed(settings: bool, silent: Option<usize>) -> (Core, Pair, Worker, Starts) {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
    let starts = ends_at_its_start(&core, silent);
    past_reset(&core, reset, || {}).await;
    one_try(&core, &starts, &pair.first).await;
    wait("the word that the try failed", || {
        (worker.work.ended(&core)["try_failed"] == true).then_some(())
    })
    .await;
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert_eq!(record["reason"], "gate_stop", "{record}");
    assert_eq!(record.get("goes_on"), None, "{record}");
    assert_eq!(record.get("until"), None, "{record}");
    assert_eq!(letters(&core), [FAILED]);
    let mut window = window(&core).await;
    let (waits, _) = tab_of(&mut window, &pair.project, &worker.terminal).await;
    assert_eq!(waits, Value::Null);
    (core, pair, worker, starts)
}

/// Event: the one try does not start. The task and the lead hear it once, also after the core has
/// started again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_does_not_start_is_said_once() {
    for &settings in ways() {
        let (mut core, _, worker, starts) = the_one_try_failed(settings, None).await;
        let record = worker.work.ended(&core);
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        core.restart();
        drop(core.owner().await);
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_eq!(worker.work.ended(&core), record);
        assert_eq!(letters(&core), [FAILED]);
        assert_eq!(starts.lock().unwrap().len(), 1);
    }
}

/// Event: after that, a reading shows room on the account. The agent is started again, and the
/// record no longer says that a try failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_reading_with_room_starts_it_after_the_try_that_failed() {
    for &settings in ways() {
        let (core, pair, worker, starts) = the_one_try_failed(settings, Some(2)).await;
        let mut owner = core.owner().await;
        let (_, seen) = tab_of(&mut owner, &pair.project, &worker.terminal).await;
        under_lock(&core, || {
            pair.first.reading(&core, 20, far_reset());
            looks_again(&core);
        });
        wait("the start after the reading", || {
            (starts.lock().unwrap().len() == 2).then_some(())
        })
        .await;
        two_looks(&core).await;
        went_on(&mut owner, &pair, &worker.terminal, &worker.launch, &starts).await;
        assert_eq!(worker.work.ended(&core)["try_failed"], Value::Null);
        // The person presses on the stopped tab they still see: the second one starts nothing.
        let relaunch = json!({"role_id": worker.started["role"]["id"],
            "expect_generation": seen, "session": "resume"});
        let late = owner
            .mutation("agent.relaunch", relaunch, Uuid::now_v7())
            .await;
        assert_eq!(late["error"]["code"], "generation_mismatch", "{late}");
        two_looks(&core).await;
        assert_eq!(starts.lock().unwrap().len(), 2);
    }
}

/// Event: after that, the person starts the agent. The record no longer says that a try failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_starts_the_agent_whose_one_try_failed() {
    for &settings in ways() {
        let (core, pair, worker, starts) = the_one_try_failed(settings, Some(2)).await;
        let mut owner = core.owner().await;
        let listed = owner
            .req("terminal.list", json!({"project_id": pair.project}))
            .await;
        let tabs = ok(&listed)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == worker.terminal["id"]);
        let relaunch = json!({"role_id": worker.started["role"]["id"],
            "expect_generation": tab.unwrap()["generation"], "session": "resume"});
        ok(&owner
            .mutation("agent.relaunch", relaunch, Uuid::now_v7())
            .await);
        went_on(&mut owner, &pair, &worker.terminal, &worker.launch, &starts).await;
        assert_eq!(starts.lock().unwrap().len(), 2);
        assert_eq!(worker.work.ended(&core)["try_failed"], Value::Null);
        // A reading with room that comes after the press starts nothing more.
        under_lock(&core, || {
            pair.first.reading(&core, 20, far_reset());
            looks_again(&core);
        });
        two_looks(&core).await;
        assert_eq!(starts.lock().unwrap().len(), 2);
    }
}

/// What the role's recovery says it waits for, as every place that names its state reads it.
async fn said_wait(client: &mut Client, project: &str, role: &Value) -> Value {
    let listed = client
        .req("role.list", json!({"project_id": project}))
        .await;
    let roles = ok(&listed)["roles"].as_array().unwrap();
    let role = roles.iter().find(|listed| listed["id"] == *role).unwrap();
    role["recovery"]["waiting"].clone()
}

/// Event: after the failed try the recovery still waits, for a reading. What the role says it waits
/// for is the try that failed, so that no place promises a start. The person's start drops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_recovery_of_a_role_whose_one_try_failed_promises_no_start() {
    for &settings in ways() {
        let (core, pair, worker, _starts) = the_one_try_failed(settings, Some(2)).await;
        let role = &worker.started["role"]["id"];
        let mut owner = core.owner().await;
        let (_, generation) = tab_of(&mut owner, &pair.project, &worker.terminal).await;
        assert_eq!(waiting(&core).1.as_deref(), Some("reading"));
        let said = said_wait(&mut owner, &pair.project, role).await;
        assert_eq!(said, "try_failed");
        let relaunch = json!({"role_id": role, "expect_generation": generation,
            "session": "resume"});
        ok(&owner
            .mutation("agent.relaunch", relaunch, Uuid::now_v7())
            .await);
        let said = said_wait(&mut owner, &pair.project, role).await;
        assert_eq!(said, Value::Null);
    }
}

/// The window of this build, which has words for the wait of a tab whose one try failed.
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

/// What the list of what waits reads of this tab, and its generation.
async fn tab_of(client: &mut Client, project: &str, terminal: &Value) -> (Value, Value) {
    let listed = client
        .req("terminal.list", json!({"project_id": project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == terminal["id"]).unwrap();
    (tab["waits"].clone(), tab["generation"].clone())
}

/// One agent with nobody above it, whose one try did not start.
struct Lone {
    core: Core,
    pair: Pair,
    started: Value,
    launch: Launch,
    window: Client,
    starts: Starts,
}

impl Lone {
    async fn new(seat: &str, settings: bool) -> Self {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (started, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, seat, seat)
            .await;
        let terminal = started["terminal"].clone();
        counted(&launch);
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        recovers_after_a_reset(&mut owner, &started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        let reset = far_reset();
        under_lock(&core, || {
            pair.first.reading(&core, 60, reset);
            pair.second.reading(&core, 100, now() + 300 * MINUTE);
        });
        let share = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &share, &[], true);
        check_gates(&core, &pair.project);
        stopped(&core, &terminal).await;
        two_looks(&core).await;
        let starts = ends_at_its_start(&core, Some(2));
        past_reset(&core, reset, || {}).await;
        one_try(&core, &starts, &pair.first).await;
        let mut window = window(&core).await;
        let until = Instant::now() + BOUND;
        while tab_of(&mut window, &pair.project, &terminal).await.0["reason"] != "try_failed" {
            assert!(Instant::now() < until, "waiting for the row");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Self {
            core,
            pair,
            started,
            launch,
            window,
            starts,
        }
    }

    async fn row(&mut self) -> Value {
        let terminal = &self.started["terminal"];
        tab_of(&mut self.window, &self.pair.project, terminal)
            .await
            .0
    }

    async fn on_the_tab(&mut self, op: &str, mut args: Value) {
        let terminal = &self.started["terminal"];
        let (_, generation) = tab_of(&mut self.window, &self.pair.project, terminal).await;
        args["role_id"] = self.started["role"]["id"].clone();
        args["expect_generation"] = generation;
        ok(&self.window.mutation(op, args, Uuid::now_v7()).await);
    }
}

/// Writes what a check of the sign-in would have found, and lets the recovery look.
fn sign_state(core: &Core, account: &Account, state: &str) {
    under_lock(core, || {
        let sql = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', ?1), updated_at = ?2
                   WHERE id = ?3";
        let changed = core.db().execute(sql, params![state, now(), account.id]);
        assert_eq!(changed.unwrap(), 1);
        looks_again(core);
    });
}

/// Event: after the failed try the account is signed out. The person has to sign in before any
/// start, so the role asks for that and the tab asks for no start; after the sign-in both ask for
/// the start again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_that_comes_first_is_asked_before_the_start() {
    for &settings in ways() {
        let mut lone = Lone::new("worker", settings).await;
        let role = lone.started["role"]["id"].clone();
        let project = lone.pair.project.clone();
        let tries = waiting(&lone.core).0;
        sign_state(&lone.core, &lone.pair.first, "signed_out");
        waits_as(&lone.core, "the wait for the sign-in", |found| {
            found.1.as_deref() == Some("sign_in")
        })
        .await;
        two_looks(&lone.core).await;
        let said = said_wait(&mut lone.window, &project, &role).await;
        assert_eq!(said, "sign_in");
        assert_eq!(lone.row().await, Value::Null);
        sign_state(&lone.core, &lone.pair.first, "signed_in");
        waits_as(&lone.core, "the wait for a reading", |found| {
            found.1.as_deref() == Some("reading")
        })
        .await;
        two_looks(&lone.core).await;
        let said = said_wait(&mut lone.window, &project, &role).await;
        assert_eq!(said, "try_failed");
        assert_eq!(lone.row().await["reason"], "try_failed");
        assert_eq!(waiting(&lone.core).0, tries);
    }
}

/// Event: the person pauses the project after the failed try. A person may start an agent in a paused
/// project and the recovery still waits for a reading, so the role and the tab go on asking for that
/// start, also after it has given up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_after_the_failed_try_leaves_the_start_asked_for() {
    for &settings in ways() {
        let mut lone = Lone::new("worker", settings).await;
        let role = lone.started["role"]["id"].clone();
        let project = lone.pair.project.clone();
        lone.core.pause_project(&project);
        under_lock(&lone.core, || looks_again(&lone.core));
        two_looks(&lone.core).await;
        assert_eq!(waiting(&lone.core).1.as_deref(), Some("reading"));
        let said = said_wait(&mut lone.window, &project, &role).await;
        assert_eq!(said, "try_failed");
        assert_eq!(lone.row().await["reason"], "try_failed");
        under_lock(&lone.core, || {
            let sql = "UPDATE recovery_episodes SET wait_started_at = wait_started_at - 86400000
                       WHERE closed_at IS NULL";
            assert_eq!(lone.core.db().execute(sql, []).unwrap(), 1);
            looks_again(&lone.core);
        });
        wait("the recovery giving up", || {
            let sql = "SELECT reason FROM recovery_episodes WHERE closed_at IS NOT NULL
                       ORDER BY closed_at DESC LIMIT 1";
            let reason = lone
                .core
                .db()
                .query_row(sql, [], |row| row.get::<_, String>(0));
            (reason.ok().as_deref() == Some("no_evidence")).then_some(())
        })
        .await;
        two_looks(&lone.core).await;
        assert_eq!(lone.row().await["reason"], "try_failed");
    }
}

/// Event: a single agent, or a lead with nobody above it, whose one try did not start. Nobody gets
/// a letter, so its tab waits for the person, once, also after the core has started again. A window
/// of the version before is told of no wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_with_nobody_above_it_waits_for_the_person_after_the_failed_try() {
    for seat in ["worker", "lead"] {
        for &settings in ways() {
            let mut lone = Lone::new(seat, settings).await;
            let row = lone.row().await;
            assert_eq!(letters(&lone.core), Vec::<String>::new());
            let mut older = lone.core.owner().await;
            let terminal = lone.started["terminal"].clone();
            let (waits, _) = tab_of(&mut older, &lone.pair.project, &terminal).await;
            assert_eq!(waits, Value::Null);
            drop(older);
            lone.core.restart();
            drop(lone.core.owner().await);
            under_lock(&lone.core, || looks_again(&lone.core));
            two_looks(&lone.core).await;
            lone.window = window(&lone.core).await;
            assert_eq!(lone.row().await, row);
            assert_eq!(lone.starts.lock().unwrap().len(), 1);
        }
    }
}

/// Event: the row goes when the agent starts again, when the person stops it, and when a reading
/// brings a new time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wait_of_the_failed_try_goes_with_a_start_a_stop_or_a_new_time() {
    for &settings in ways() {
        let mut lone = Lone::new("worker", settings).await;
        lone.on_the_tab("agent.relaunch", json!({"session": "resume"}))
            .await;
        let terminal = lone.started["terminal"].clone();
        went_on(
            &mut lone.window,
            &lone.pair,
            &terminal,
            &lone.launch,
            &lone.starts,
        )
        .await;
        assert_eq!(lone.row().await, Value::Null);

        let mut lone = Lone::new("worker", settings).await;
        lone.on_the_tab("agent.stop", json!({})).await;
        assert_eq!(lone.row().await, Value::Null);

        let mut lone = Lone::new("worker", settings).await;
        under_lock(&lone.core, || {
            lone.pair.first.reading(&lone.core, 100, far_reset());
            looks_again(&lone.core);
        });
        let until = Instant::now() + BOUND;
        while lone.row().await != Value::Null {
            assert!(Instant::now() < until, "waiting for the row to go");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// Event: the client of that try meets the limit and names a new time. The agent waits for that
/// one, and once it has passed there is one try again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_that_the_try_meets_is_waited_for_until_its_new_time() {
    for &settings in ways() {
        let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
        let starts = ends_at_its_start(&core, None);
        past_reset(&core, reset, || {}).await;
        one_try(&core, &starts, &pair.first).await;
        // What the client said of its limit.
        let next = far_reset();
        under_lock(&core, || {
            pair.first.reading(&core, 100, next);
            looks_again(&core);
        });
        waits_as(&core, "the wait for the new time", |found| {
            found.2 == Some(next)
        })
        .await;
        // The record goes on by the new time, whatever was said of the try.
        wait("the new time on the record", || {
            let record = worker.work.ended(&core);
            (record["goes_on"] == true
                && record["until"] == json!(timestamp(next))
                && record.get("try_failed").is_none())
            .then_some(())
        })
        .await;
        assert_eq!(starts.lock().unwrap().len(), 1);
        past_reset(&core, next, || {}).await;
        wait("the try after the new time", || {
            (starts.lock().unwrap().len() == 2).then_some(())
        })
        .await;
    }
}

/// Event: the client of that try meets the limit and names no time. Nothing more is promised.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_without_a_new_time_gets_no_other_try() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        let starts = ends_at_its_start(&core, None);
        past_reset(&core, reset, || {}).await;
        one_try(&core, &starts, &pair.first).await;
        under_lock(&core, || {
            full_with_no_reset(&core, &pair.first);
            looks_again(&core);
        });
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_eq!(starts.lock().unwrap().len(), 1);
        assert_eq!(waiting(&core).2, None);
    }
}

/// Event: nobody named a time for the limit at which the agent stands. Nothing is guessed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_without_any_time_is_not_tried() {
    for &settings in ways() {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        nowhere_to_go(&core, &pair, false, None);
        under_lock(&core, || full_with_no_reset(&core, &pair.first));
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_no_launch(&core);
        assert_eq!(waiting(&core).2, None);
    }
}

/// Event: the account is signed out when its reset passes. Whatever the time says, it takes no try.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signed_out_account_is_not_tried_whatever_the_time_says() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        under_lock(&core, || {
            let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out'),
                       updated_at = ?1 WHERE id = ?2";
            let out = core.db().execute(out, params![now(), pair.first.id]);
            assert_eq!(out.unwrap(), 1);
        });
        past_reset(&core, reset, || {}).await;
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_no_launch(&core);
    }
}

/// Event: before the announced reset a reading shows room on the account that cannot be asked, its
/// client says nothing of who is signed in, and a key can have been signed in outside adehq since.
/// The stored sign-in does not say who pays: nothing is started until the client names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_client_is_not_replaced_by_the_stored_sign_in_before_the_reset() {
    for &settings in ways() {
        let (core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
        client_says(&pair.first, "silent");
        under_lock(&core, || {
            pair.first.reading(&core, 20, reset);
            looks_again(&core);
        });
        let started = wait("a start, or the wait for the sign-in", || {
            if core.launches.try_recv().is_ok() {
                return Some(true);
            }
            let (_, reason, _) = waiting_now(&core)?;
            (reason.as_deref() == Some("sign_in_check")).then_some(false)
        })
        .await;
        assert!(
            !started,
            "a start on the stored sign-in of a client that said nothing"
        );
        assert!(questions(&pair.first) > 0);
        two_looks(&core).await;
        assert_no_launch(&core);

        client_says(&pair.first, "claude.ai");
        under_lock(&core, || looks_again(&core));
        let launch = (core.launches.recv_timeout(BOUND))
            .expect("the agent goes on when its client names the plan");
        assert_resume(&launch, &pair.first, &worker.launch);
    }
}

/// Event: another session of the account brings numbers before the recovery looks: they decide.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_of_another_session_decides_before_the_time_does() {
    for &settings in ways() {
        let (core, pair, _, reset) = stopped_with_nowhere_to_go(settings).await;
        // The recovery does not look until the case says so: the numbers are there first.
        under_lock(&core, || {
            let later = "UPDATE recovery_episodes SET due_at = ?1, wait_due_at = NULL
                         WHERE state = 'waiting'";
            let held = core.db().execute(later, [now() + 60 * MINUTE]);
            assert_eq!(held.unwrap(), 1);
        });
        reset_comes(&core, reset);
        let next = now() + 30 * MINUTE;
        under_lock(&core, || {
            pair.first.reading(&core, 100, next);
            looks_again(&core);
        });
        waits_as(&core, "the wait for that time", |found| {
            found.2 == Some(next)
        })
        .await;
        assert_no_launch(&core);
    }
}

/// How many notices have gone to the person.
fn person_notices(core: &Core) -> usize {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter(|event| {
            matches!(event.stage, ade_platform::Stage::Core(name) if name.starts_with("notifications."))
        })
        .count()
}

/// Event: the move found no account, and both are full when the first one's reset has passed, on
/// accounts that cannot be asked: how every Windows computer stands. A try by the time goes before
/// the numbers are there and shows nothing. The record has the new time, and nobody hears of the
/// stop again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_waiting_past_its_reset_on_accounts_that_cannot_be_asked_has_the_new_time() {
    for &settings in ways() {
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
        of_an_organisation(&pair.first, settings);
        of_an_organisation(&pair.second, settings);
        let reset = far_reset();
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        under_lock(&core, || pair.first.reading(&core, 60, reset));
        let share = [(&pair.first, Some(50)), (&pair.second, None)];
        let full = NoStart::AccountFull;
        moved_without_a_start(&core, &pair, &worker.terminal, &share, full, reset);
        wait("the notice", || {
            (!worker.work.told(&core).is_empty()).then_some(())
        })
        .await;
        two_looks(&core).await;
        let (mut record, _) = recorded(&core, &worker.work);
        assert_eq!(record["goes_on"], true, "{record}");
        let told = worker.work.told(&core);
        let noticed = person_notices(&core);

        let later = now() + 300 * MINUTE;
        past_reset(&core, reset, || {
            pair.first.reading(&core, 100, later);
            pair.second.reading(&core, 100, later);
        })
        .await;
        record["until"] = json!(timestamp(later));
        wait("the end of the try by the time", || {
            (written_off(&core) == 1).then_some(())
        })
        .await;
        wait("the new time", || {
            (worker.work.ended(&core) == record).then_some(())
        })
        .await;
        two_looks(&core).await;
        assert_eq!(worker.work.ended(&core), record);
        assert_eq!(worker.work.told(&core), told);
        assert_eq!(person_notices(&core), noticed);
    }
}

/// Event: the client of that try shows its session and then runs into its limit, with a new time.
/// The old time gives no other try, and the agent stays as it stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_runs_into_its_limit_gets_no_other_try_by_the_old_time() {
    for &settings in ways() {
        let (core, pair, worker, reset) =
            stopped_with_nowhere_to_go_in(watching_long(), settings).await;
        past_reset(&core, reset, || {}).await;
        let tried = last_launch(&core);
        assert_resume(&tried, &pair.first, &worker.launch);
        let terminal = json!({"id": worker.terminal["id"], "generation": 2});
        let mut peer = verified_claude(&core, &terminal, &tried, true).await;

        let failure = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
            "session_id": tried.session});
        hook(&mut peer, &terminal, "StopFailure", failure).await;
        wait("the rate-limit failure", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
        })
        .await;
        let next = far_reset() / 1000;
        let window = json!({"used_percentage": 100, "resets_at": next});
        // The prompt marks a new answer of the API: only such a line reaches the account.
        let payload = json!({"session_id": tried.session, "prompt_id": "after-the-try",
            "rate_limits": {"five_hour": window}});
        let line = json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal["id"], "generation": terminal["generation"],
            "source": "claude_statusline", "event": null, "payload": payload,
            "truncated": false, "payload_bytes": payload.to_string().len(),
        }});
        peer.send(&line).await;
        wait("the full window", || {
            (adapter(&core, &terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
        })
        .await;
        // The account's own record has the reset that the client named.
        wait("the reset on the account", || {
            let sql = "SELECT json_extract(reading, '$.windows[0].resets_at')
                       FROM account_readings WHERE account_id = ?1";
            let row = core
                .db()
                .query_row(sql, [&pair.first.id], |row| row.get::<_, Option<String>>(0));
            (row.ok().flatten()? == timestamp(next * 1_000)).then_some(())
        })
        .await;
        // The account is full by that number and so is the other one, so adehq stops the agent
        // as soon as it reports idle, and waits for the new reset. The stop takes the idle mark
        // away again: the case waits for the end.
        report_idle(&mut peer, &terminal, &tried).await;
        wait("the stop at the limit", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "ended").then_some(())
        })
        .await;
        // The recovery has judged the end of the try: until then no row waits.
        let judged = "recovery_episodes WHERE closed_at IS NULL AND state = 'waiting'
                      AND wait_reason = 'limit'";
        wait("limit", || (counted_rows(&core, judged) == 1).then_some(())).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        under_lock(&core, || looks_again(&core));
        two_looks(&core).await;
        assert_no_launch(&core);
        let record = worker.work.ended(&core);
        assert_eq!(record["reason"], "no_account", "{record}");
        assert_eq!(record["until"], timestamp(next * 1_000), "{record}");
        let limit = Some("limit".to_owned());
        assert_eq!(waiting(&core), (1, limit, Some(next * 1_000)));
    }
}

/// The restarted client's turn is refused at a window that resets then, and its session reports
/// that window of the account.
async fn meets_its_limit(
    core: &Core,
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    account: &Account,
) {
    let failure = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
        "session_id": launch.session});
    hook(peer, terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let next = far_reset() / 1000;
    let window = json!({"used_percentage": 100, "resets_at": next});
    let payload = json!({"session_id": launch.session, "prompt_id": "after-the-try",
        "rate_limits": {"five_hour": window}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": payload,
        "truncated": false, "payload_bytes": payload.to_string().len(),
    }});
    peer.send(&line).await;
    wait("the reset on the account", || {
        let sql = "SELECT json_extract(reading, '$.windows[0].resets_at')
                   FROM account_readings WHERE account_id = ?1";
        let row = core
            .db()
            .query_row(sql, [&account.id], |row| row.get::<_, Option<String>>(0));
        (row.ok().flatten()? == timestamp(next * 1_000)).then_some(())
    })
    .await;
}

/// Event: the client of the one try meets its limit again with a new time, and the other account,
/// which nobody can ask either, is read with room. The agent goes there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_runs_into_its_limit_goes_on_on_the_account_with_room() {
    for &settings in ways() {
        let (core, pair, worker, reset) =
            stopped_with_nowhere_to_go_in(watching_long(), settings).await;
        of_an_organisation(&pair.second, settings);
        past_reset(&core, reset, || {}).await;
        let tried = last_launch(&core);
        assert_resume(&tried, &pair.first, &worker.launch);
        let terminal = json!({"id": worker.terminal["id"], "generation": 2});
        let mut peer = verified_claude(&core, &terminal, &tried, true).await;
        meets_its_limit(&core, &mut peer, &terminal, &tried, &pair.first).await;
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        under_lock(&core, || {
            pair.second.reading(&core, 20, now() + 300 * MINUTE);
        });
        report_idle(&mut peer, &terminal, &tried).await;
        assert_resume(&last_launch(&core), &pair.second, &worker.launch);
    }
}

/// Event: the account is read as full until later before the announced time passes, and then the
/// other one has room. The announced time brings no start on the full account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_read_as_full_before_the_announced_time_is_not_tried() {
    for &settings in ways() {
        let (core, pair, worker, reset) =
            stopped_with_nowhere_to_go_in(watching_long(), settings).await;
        of_an_organisation(&pair.second, settings);
        let later = now() + 300 * MINUTE;
        under_lock(&core, || pair.first.reading(&core, 100, later));
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        past_reset(&core, reset, || pair.second.reading(&core, 20, later)).await;
        assert_resume(&last_launch(&core), &pair.second, &worker.launch);
        two_looks(&core).await;
        assert_no_launch(&core);
    }
}

/// Event: after the failed try the account is put on hold for a while. The role says that it waits
/// for the hold, and once that is lifted it asks for the start again, and nobody hears a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_after_the_failed_try_says_itself_and_takes_no_word_of_it() {
    for &settings in ways() {
        let (core, pair, worker, _starts) = the_one_try_failed(settings, Some(2)).await;
        let role = &worker.started["role"]["id"];
        let mut owner = core.owner().await;
        let held = hold(&core, &pair.project, &pair.first).await;
        under_lock(&core, || looks_again(&core));
        waits_for(&core, "account_held").await;
        let said = said_wait(&mut owner, &pair.project, role).await;
        assert_eq!(said, "account_held");
        lift(&core, &pair.project, &held).await;
        under_lock(&core, || looks_again(&core));
        waits_for(&core, "reading").await;
        two_looks(&core).await;
        let said = said_wait(&mut owner, &pair.project, role).await;
        assert_eq!(said, "try_failed");
        assert_eq!(worker.work.ended(&core)["try_failed"], true);
        assert_eq!(letters(&core), [FAILED]);
    }
}

/// Event: the same for an agent with nobody above it: while the hold lasts, the list of what waits
/// shows the refused move that the hold causes, and afterwards the failed try again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_after_the_failed_try_stands_in_the_list_in_its_place() {
    for &settings in ways() {
        let mut lone = Lone::new("worker", settings).await;
        let line = lone.row().await;
        let held = hold(&lone.core, &lone.pair.project, &lone.pair.first).await;
        under_lock(&lone.core, || looks_again(&lone.core));
        waits_for(&lone.core, "account_held").await;
        assert_eq!(lone.row().await["reason"], "move_blocked");
        lift(&lone.core, &lone.pair.project, &held).await;
        under_lock(&lone.core, || looks_again(&lone.core));
        waits_for(&lone.core, "reading").await;
        two_looks(&lone.core).await;
        // The same line, with the time of the try that failed.
        assert_eq!(lone.row().await, line);
    }
}

/// Waits for this wait of the role's recovery.
async fn waits_for(core: &Core, reason: &str) {
    wait(reason, || {
        (waiting(core).1.as_deref() == Some(reason)).then_some(())
    })
    .await;
}

/// Every way of signing in that Claude Code tells, and one that nobody told. `claude.ai` is the plan's
/// own.
const METHODS: [Option<&str>; 6] = [
    Some("claude.ai"),
    Some("api_key"),
    Some("api_key_helper"),
    Some("third_party"),
    Some("oauth_token"),
    None,
];

/// What Claude Code answers from here on when it is asked who is signed in to the account, and the
/// check that hears it. `None`: a stored sign-in whose method nobody told.
async fn signs_in(core: &Core, account: &Account, method: Option<&str>) {
    if let Some(method) = method {
        fs::write(account.home.join("auth-method"), method).unwrap();
        let mut owner = core.owner().await;
        let asked = json!({"account_id": account.id});
        ok(&owner.req("account.check_sign_in", asked).await);
    } else {
        // The client names no method from here on either.
        fs::write(account.home.join("auth-method"), "untold").unwrap();
        let untold = "UPDATE accounts SET sign_in = json_remove(sign_in, '$.method')
                      WHERE id = ?1";
        let changed = under_lock(core, || core.db().execute(untold, [&account.id]));
        assert_eq!(changed.unwrap(), 1);
    }
    let asked = "SELECT kind, overage, json_extract(sign_in, '$.method')
                 FROM accounts WHERE id = ?1";
    let found: (String, String, Option<String>) = core
        .db()
        .query_row(asked, [&account.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    eprintln!("ran: the account stands as {found:?}");
    let expected = (
        "subscription".into(),
        "none".into(),
        method.map(String::from),
    );
    assert_eq!(found, expected);
}

/// The recovery has judged the agent after the announced time and started nothing: it waits for a
/// reading or for the client's answer, or it ended at the billing route. Returns what was started
/// instead.
async fn judged(core: &Core, account: &Account) -> Option<Launch> {
    // A look that changes neither the reason nor the awaited time writes no row. So one more is
    // brought about now, after the announced time, and seen by the due time that it sets.
    let looked = under_lock(core, || {
        looks_again(core);
        now()
    });
    let waits = format!(
        "recovery_episodes WHERE state = 'waiting' AND due_at > {looked}
         AND wait_reason IN ('reading', 'sign_in_check')"
    );
    let refused = "recovery_episodes WHERE state = 'failed' AND reason = 'billing_route'";
    let until = Instant::now() + BOUND;
    loop {
        if let Ok(launch) = core.launches.try_recv() {
            return Some(launch);
        }
        if counted_rows(core, &waits) + counted_rows(core, refused) > 0 {
            break;
        }
        if Instant::now() >= until {
            tells(core, "neither");
            let asked = "SELECT sign_in, (SELECT reading FROM account_readings
                             WHERE account_id = accounts.id) FROM accounts WHERE id = ?1";
            let stored: (String, Option<String>) = core
                .db()
                .query_row(asked, [&account.id], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap();
            let open = "SELECT json_object('checked', checked_at, 'due', due_at, 'wait',
                            wait_reason) FROM recovery_episodes";
            let open: String = core.db().query_row(open, [], |row| row.get(0)).unwrap();
            panic!("no judgement after {looked}: {stored:?} {open}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    two_looks(core).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    core.launches.try_recv().ok()
}

/// Why adehq never asks for the limits of an account: a rule of an organisation in its folder, the
/// system, or a plan that Claude Code does not answer for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unasked {
    Rule,
    Windows,
    Plan,
}

fn unasked_ways() -> &'static [Unasked] {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        &[Unasked::Rule, Unasked::Windows, Unasked::Plan]
    } else {
        &[Unasked::Rule, Unasked::Plan]
    }
}

/// When the five-hour window of the stored reading ends.
fn stored_reset(core: &Core, account: &Account) -> Option<String> {
    let asked = "SELECT json_extract(reading, '$.windows[0].resets_at')
                 FROM account_readings WHERE account_id = ?1";
    let found: Option<String> = core
        .db()
        .query_row(asked, [&account.id], |row| row.get(0))
        .unwrap();
    assert!(found.is_some(), "no stored reset");
    found
}

fn never_asked_by(core: &Core, account: &Account, way: Unasked) {
    let reset = stored_reset(core, account);
    match way {
        Unasked::Rule => of_an_organisation(account, true),
        Unasked::Windows => {}
        Unasked::Plan => {
            // Such a plan has its numbers from the status line alone, and only those stay beside
            // the reason that nobody asks.
            let told = "UPDATE account_readings
                        SET reading = json_remove(json_set(reading, '$.source', 'claude_statusline'), '$.asked_at')
                        WHERE account_id = ?1";
            let changed = under_lock(core, || core.db().execute(told, [&account.id]));
            assert_eq!(changed.unwrap(), 1);
            let service = core.service();
            let handle = service.store_handle().unwrap();
            let why = crate::wire::usage::UsageNoneWhy::ClaudePlanUnsupported;
            let saved = {
                let mut db = handle.lock().unwrap();
                let row = db.account(&account.id).ok().flatten();
                row.map(|mut row| db.save_claude_limit_failure(&mut row, why, now()))
            };
            saved.expect("the account").unwrap();
        }
    }
    assert_eq!(stored_reset(core, account), reset, "{way:?}");
}

/// What Claude Code alone knows from here on, with no check of adehq's: the person signs in outside
/// it. `silent`: it gives no answer.
fn client_says(account: &Account, method: &str) {
    fs::write(account.home.join("auth-method"), method).unwrap();
}

/// How often the client of this account was asked who is signed in, since a case named a method.
fn questions(account: &Account) -> usize {
    fs::read(account.home.join("asked")).map_or(0, |asked| asked.len())
}

/// The history says that the recovery waits for the client's answer.
async fn waits_for_an_answer(core: &Core, since: i64) {
    let waits = format!(
        "recovery_history WHERE at >= {since} AND kind = 'waiting' AND reason = 'sign_in_check'"
    );
    wait("the wait for the client's answer", || {
        (counted_rows(core, &waits) > 0).then_some(())
    })
    .await;
    two_looks(core).await;
}

/// Brings about one look of the recovery, and sees it by the due time that it sets.
async fn one_more_look(core: &Core) {
    let looked = under_lock(core, || {
        looks_again(core);
        now()
    });
    let seen = format!(
        "recovery_episodes WHERE closed_at IS NULL AND (state <> 'waiting' OR due_at > {looked})"
    );
    wait("one more look", || {
        (counted_rows(core, &seen) > 0).then_some(())
    })
    .await;
    two_looks(core).await;
}

/// Prints what a person sees of the agent, and how its recovery stands.
async fn shows(core: &Core, pair: &Pair, worker: &Worker, what: &str) {
    let mut owner = core.owner().await;
    let listed = owner
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == worker.terminal["id"]);
    let asked = "SELECT state, reason, wait_reason, attempts FROM recovery_episodes";
    let episode: (String, Option<String>, Option<String>, i64) = core
        .db()
        .query_row(asked, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap();
    let tab = tab.unwrap();
    let roles = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    let roles = ok(&roles)["roles"].as_array().unwrap();
    let role = roles
        .iter()
        .find(|role| role["id"] == worker.started["role"]["id"]);
    eprintln!(
        "ran: {what}: episode={episode:?} tab_state={} waits={} row={} record={}",
        tab["state"],
        tab["waits"],
        role.expect("the role is listed")["recovery"],
        worker.work.ended(core)
    );
}

/// The starts of this agent's tab so far.
fn generations(core: &Core, worker: &Worker) -> i64 {
    let id = worker.terminal["id"].as_str().unwrap();
    counted_rows(core, &format!("generations WHERE terminal_id = '{id}'"))
}

/// Event: the core starts again while a stopped agent waits for the reset of an account that cannot
/// be asked. By the announced time only the plan's own sign-in is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_core_starts_no_key_by_the_time() {
    for &settings in ways() {
        for method in METHODS {
            eprintln!("ran: body of the new core, settings {settings}, {method:?}");
            let (mut core, pair, worker, reset) = stopped_with_nowhere_to_go(settings).await;
            signs_in(&core, &pair.first, method).await;
            let before = generations(&core, &worker);
            core.restart();
            // The new core has opened its store once it answers.
            drop(core.owner().await);
            past_reset(&core, reset, || {}).await;
            if method == Some("claude.ai") {
                assert_resume(&last_launch(&core), &pair.first, &worker.launch);
                shows(
                    &core,
                    &pair,
                    &worker,
                    &format!("settings {settings}, started"),
                )
                .await;
                continue;
            }
            let started = judged(&core, &pair.first).await;
            tells(&core, "after");
            shows(
                &core,
                &pair,
                &worker,
                &format!("settings {settings}, {method:?}"),
            )
            .await;
            assert!(started.is_none(), "{method:?}");
            assert_eq!(generations(&core, &worker), before, "{method:?}");
        }
    }
}

/// Event: the agent was moved away, its tries there are used up, and the announced time of the
/// account that was left passes. Only the plan's own sign-in takes it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_is_no_way_back_by_the_time() {
    for &settings in ways() {
        for method in METHODS {
            eprintln!("ran: body of the way back, settings {settings}, {method:?}");
            let (core, pair, worker, reset, _) =
                tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
            of_an_organisation(&pair.first, settings);
            client_says(&pair.second, "claude.ai");
            ends_at_its_start_as_told(&core);
            signs_in(&core, &pair.first, method).await;
            works_after_the_failed_tries(&core).await;
            eprintln!(
                "ran: the left account is {}, the second {}",
                pair.first.id, pair.second.id
            );
            tells(&core, "before");
            let before = admitted(&core).len();
            let came = past_reset(&core, reset, || {}).await;
            eprintln!("ran: the reset came at {came}");
            if method == Some("claude.ai") {
                assert_resume(&last_launch(&core), &pair.first, &worker.launch);
                shows(
                    &core,
                    &pair,
                    &worker,
                    &format!("settings {settings}, taken back"),
                )
                .await;
                tells(&core, "after");
                taken_back_by_the_time(&core, before, &pair.first);
                continue;
            }
            let launch = last_launch(&core);
            let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
            eprintln!("ran: a start on {home:?}");
            assert_resume(&launch, &pair.second, &worker.launch);
            if method.is_none() {
                // This one is the choice and not the client: a stored sign-in whose method nobody
                // told is passed by before any question.
                assert_eq!(questions(&pair.first), 0);
            }
            two_looks(&core).await;
            tells(&core, "after");
            left_alone(&core, before, &pair.first);
            assert!(core.launches.try_recv().is_err(), "{method:?}");
        }
    }
}

/// A stopped agent with nowhere to go, its account never asked in this way, and a new core.
async fn waiting_in_a_new_core(way: Unasked) -> (Core, Pair, Worker, i64) {
    let (mut core, pair, worker, reset) = stopped_with_nowhere_to_go(way == Unasked::Rule).await;
    never_asked_by(&core, &pair.first, way);
    core.restart();
    // The new core has opened its store once it answers.
    drop(core.owner().await);
    // The announced reset still stands before its time passes.
    assert_eq!(stored_reset(&core, &pair.first), Some(timestamp(reset)));
    (core, pair, worker, reset)
}

/// Event: the core starts again while such an agent waits, and the person has signed the account in
/// with a key outside adehq since. Only the client knows, and it is asked before the start by time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_core_starts_no_key_signed_in_outside_adehq() {
    for &way in unasked_ways() {
        eprintln!("ran: body of the new core, signed in outside, {way:?}");
        let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
        client_says(&pair.first, "api_key");
        // Woken in the middle of its look, the recovery would look once more and ask again.
        reset_comes(&core, reset);
        a_whole_pass(&core).await;
        let started = judged(&core, &pair.first).await;
        let home = started
            .as_ref()
            .and_then(|launch| launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")));
        let asked = questions(&pair.first);
        eprintln!("ran: signed in outside, {way:?}: a start on {home:?}, asked {asked}");
        tells(&core, "after");
        shows(&core, &pair, &worker, "signed in outside").await;
        assert!(started.is_none(), "{way:?}: started on a key");
        assert_eq!(asked, 1, "{way:?}");
    }
}

/// Event: the account stands with the token of a subscription, as it did when its numbers were read,
/// and the announced time passes. The agent goes on there as with the plan's own sign-in, once the
/// client names the token now. Where it names a key, or gives no answer, the stored token starts
/// nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_the_time_an_agent_goes_on_where_the_client_names_its_token_now() {
    for &way in unasked_ways() {
        for method in ["oauth_token", "api_key", "silent"] {
            let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
            let told = "UPDATE accounts SET sign_in = json_set(sign_in, '$.method', 'oauth_token')
                        WHERE id = ?1";
            let changed = under_lock(&core, || core.db().execute(told, [&pair.first.id]));
            assert_eq!(changed.unwrap(), 1);
            if method == "oauth_token" {
                payer_files::Names::Token.written(&core, &pair.first);
            }
            client_says(&pair.first, method);
            eprintln!("ran: a stored token, {way:?}, the client says {method}");
            let since = now();
            past_reset(&core, reset, || {}).await;
            if method == "oauth_token" {
                assert_resume(&last_launch(&core), &pair.first, &worker.launch);
                assert_eq!(questions(&pair.first), 1, "{way:?}");
                continue;
            }
            let started = judged(&core, &pair.first).await;
            shows(&core, &pair, &worker, &format!("a stored token, {method}")).await;
            assert!(started.is_none(), "{way:?}, {method}");
            assert!(questions(&pair.first) > 0, "{way:?}, {method}");
            if method == "silent" {
                waits_for_an_answer(&core, since).await;
                assert_eq!(waiting(&core).1.as_deref(), Some("sign_in_check"));
            } else {
                let ended = "recovery_episodes WHERE state = 'failed' AND reason = 'billing_route'";
                assert_eq!(counted_rows(&core, ended), 1, "{way:?}");
            }
        }
    }
}

/// Event: the three tries on the second account have failed, and something wakes the recovery before
/// the announced reset of the first one. The second account has room, and its stored sign-in still
/// names the plan, but its client says that a key pays, or gives no answer. That try rests on no
/// time, and it starts nothing either. By the plan that the client names it is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_woken_before_the_announced_reset_starts_no_key_that_only_the_client_knows() {
    let mut all = Vec::new();
    let mut expected = Vec::new();
    for &way in unasked_ways() {
        for method in ["api_key", "silent", "claude.ai"] {
            let (core, pair, _worker, reset, _) =
                tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
            never_asked_by(&core, &pair.second, way);
            works_after_the_failed_tries(&core).await;
            client_says(&pair.second, method);
            sign_state(&core, &pair.first, "signed_out");
            let mut started = wait("the question of this try, or its start", || {
                if let Ok(launch) = core.launches.try_recv() {
                    return Some(Some(launch));
                }
                (questions(&pair.second) > 0).then_some(None)
            })
            .await;
            if started.is_none() {
                two_looks(&core).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                started = core.launches.try_recv().ok();
            }
            assert!(now() < reset, "the reset has not come");
            let asked = questions(&pair.second);
            let home = (started.as_ref())
                .and_then(|launch| launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")));
            eprintln!(
                "ran: a try woken early, {way:?}, {method}: a start on {home:?}, asked {asked}"
            );
            all.push((format!("{way:?} {method}"), usize::from(started.is_some())));
            expected.push((
                format!("{way:?} {method}"),
                usize::from(method == "claude.ai"),
            ));
        }
    }
    assert_eq!(all, expected);
}

/// The same setting with the plan's own sign-in: it is asked once and started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_core_starts_the_plan_that_the_client_names_now() {
    for &way in unasked_ways() {
        eprintln!("ran: body of the new core, asked and started, {way:?}");
        let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
        client_says(&pair.first, "claude.ai");
        past_reset(&core, reset, || {}).await;
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
        two_looks(&core).await;
        let asked = questions(&pair.first);
        eprintln!("ran: {way:?}: started, asked {asked}");
        assert_eq!(asked, 1, "{way:?}");
    }
}

/// Event: the client gives no answer at the announced time, and one later. Nothing is started on the
/// stored word, and the agent goes on once the answer comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_core_waits_for_the_answer_of_a_silent_client() {
    for &way in unasked_ways() {
        eprintln!("ran: body of the new core, no answer and then one, {way:?}");
        let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
        client_says(&pair.first, "silent");
        let since = now();
        reset_comes(&core, reset);
        waits_for_an_answer(&core, since).await;
        shows(&core, &pair, &worker, "no answer").await;
        assert!(core.launches.try_recv().is_err(), "{way:?}");
        assert_eq!(questions(&pair.first), 1, "{way:?}");
        // One question at each look, and no start on the stored word.
        one_more_look(&core).await;
        assert!(core.launches.try_recv().is_err(), "{way:?}");
        assert_eq!(questions(&pair.first), 2, "{way:?}");
        client_says(&pair.first, "claude.ai");
        under_lock(&core, || looks_again(&core));
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
        assert_eq!(questions(&pair.first), 3, "{way:?}");
    }
}

/// The client works again only after the failed tries. A change that a scene makes to an account can
/// wake the recovery for one more try where the agent is, before the announced time: that one runs
/// while the client still fails, and is over before the client works.
async fn works_after_the_failed_tries(core: &Core) {
    once_the_tries_are_over(core, || works_again(core)).await;
}

/// The recovery has looked, and no try of it runs.
async fn tries_are_over(core: &Core) {
    once_the_tries_are_over(core, || {}).await;
}

/// The same, and `change` is made while no try can begin: a try that has asked the client already is
/// not seen in the store before its start is admitted, and its process would come after the change.
async fn once_the_tries_are_over(core: &Core, change: impl FnOnce()) {
    let service = core.service();
    let recovery = &service.recovery;
    let running = "recovery_episodes WHERE state IN ('starting', 'verifying', 'watching')";
    for _ in 0..2 {
        // The first of the two passes began after this moment, and it is over.
        let begun = recovery.passes_begun();
        wait("a whole pass of the recovery with no try left", || {
            let passed = recovery.passes_begun() >= begun + 2;
            (passed && counted_rows(core, running) == 0).then_some(())
        })
        .await;
    }
    let _writer = wait("a moment without a try", || {
        let writer = recovery.try_writer()?;
        (counted_rows(core, running) == 0).then_some(writer)
    })
    .await;
    change();
}

/// The starts that a recovery has admitted on the accounts of this core: the account, when, whether
/// its announced reset let the start go on, and whether Claude Code was asked for it first.
fn admitted(core: &Core) -> Vec<(String, i64, bool, bool)> {
    let all = crate::supervisor::duty::ADMITTED.lock().unwrap().clone();
    let ours = |account: &str| counted_rows(core, &format!("accounts WHERE id = '{account}'")) == 1;
    all.into_iter().filter(|one| ours(&one.0)).collect()
}

/// Of the starts admitted since there were `before` of them, the account that was left has one by
/// its announced time. Claude Code was asked before each.
#[track_caller]
fn taken_back_by_the_time(core: &Core, before: usize, left: &Account) {
    let made = admitted(core).split_off(before);
    assert!(made.iter().all(|one| one.3), "{made:?}");
    assert!(made.iter().any(|one| one.0 == left.id && one.2), "{made:?}");
}

/// Of the starts admitted since there were `before` of them, none is on the account that was left
/// and none goes by an announced time. Claude Code was asked before each.
#[track_caller]
fn left_alone(core: &Core, before: usize, left: &Account) {
    let made = admitted(core).split_off(before);
    assert!(made.iter().all(|one| one.3), "{made:?}");
    assert!(
        made.iter().all(|one| one.0 != left.id && !one.2),
        "{made:?}"
    );
}

/// The tries on the second account are spent, and the first is never asked in this way.
async fn ready_for_the_way_back(
    way: Unasked,
    approve_copy_to_second: bool,
) -> (Core, Pair, Worker, i64) {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(approve_copy_to_second).await;
    never_asked_by(&core, &pair.first, way);
    works_after_the_failed_tries(&core).await;
    assert_eq!(stored_reset(&core, &pair.first), Some(timestamp(reset)));
    (core, pair, worker, reset)
}

/// Event: the same on the way back to an account that was left: the key that only the client knows
/// of is not started, nor is the token of a subscription, and the try that is kept goes where the
/// move put the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_signed_in_outside_adehq_is_no_way_back() {
    for (&way, method) in (unasked_ways().iter())
        .flat_map(|way| ["api_key", "oauth_token"].map(|method| (way, method)))
    {
        eprintln!("ran: body of the way back, signed in outside with {method}, {way:?}");
        let (core, pair, worker, reset) =
            ready_for_the_way_back(way, /* approve_copy_to_second */ true).await;
        client_says(&pair.first, method);
        client_says(&pair.second, "claude.ai");
        let before = admitted(&core).len();
        // Woken in the middle of its look, the recovery would look once more and ask again.
        let came = reset_comes(&core, reset);
        a_whole_pass(&core).await;
        eprintln!("ran: the reset came at {came}");
        let launch = last_launch(&core);
        let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
        let (first, second) = (questions(&pair.first), questions(&pair.second));
        eprintln!(
            "ran: signed in outside with {method}, {way:?}: a start on {home:?}, asked {first} and {second}"
        );
        tells(&core, "after");
        left_alone(&core, before, &pair.first);
        assert_resume(&launch, &pair.second, &worker.launch);
        assert_eq!(first, 1, "{method}, {way:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_askable_spare_does_not_inherit_the_left_accounts_announced_reset() {
    use crate::ipc::control::tests::account_plan::extra_usage::recorded_claude_reply;

    if !require_probe() {
        return;
    }
    let (core, pair, _worker, reset) =
        ready_for_the_way_back(Unasked::Rule, /* approve_copy_to_second */ true).await;
    fs::create_dir_all(core.service().platform.paths.home()).unwrap();
    let asks = Arc::new(AtomicUsize::new(0));
    let starts = Arc::new(AtomicUsize::new(0));
    let spare = pair.second.home.clone();
    let (program, _) = client(&core);
    let (asked, launched) = (asks.clone(), starts.clone());
    once_the_tries_are_over(&core, || {
        core.machine.register_program(
            &program,
            Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
                let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                let on_spare = home == Some(spare.as_os_str());
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        let method = if on_spare { "claude.ai" } else { "api_key" };
                        let status = json!({"authMethod":method, "subscriptionType":"pro",
                            "configDirectory":home.map(PathBuf::from)});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                    }
                    ["mcp", "serve"] => claude_answers::answer(&ctx),
                    ["--safe-mode", ..] => {
                        let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                        assert_eq!(request["request"]["subtype"], "get_usage");
                        assert!(on_spare, "the left account cannot be asked");
                        asked.fetch_add(1, Ordering::SeqCst);
                        let limits = claude_answers::Limits::recorded(now());
                        let (reply, kept) = recorded_claude_reply(limits, json!(true));
                        claude_answers::keep(&ctx, kept);
                        claude_answers::reply(&ctx, &request, reply);
                    }
                    _ => {
                        launched.fetch_add(1, Ordering::SeqCst);
                        ctx.exit(1);
                    }
                }
            }),
        );
    })
    .await;

    reset_comes(&core, reset);
    wait("the spare's charge check or its process", || {
        (asks.load(Ordering::SeqCst) > 0 || starts.load(Ordering::SeqCst) > 0).then_some(())
    })
    .await;
    assert!(
        asks.load(Ordering::SeqCst) > 0,
        "the spare needs its own answer"
    );
    two_looks(&core).await;
    assert_eq!(starts.load(Ordering::SeqCst), 0);
    assert_no_launch(&core);
    let handle = store(&core);
    let store = handle.lock().unwrap();
    let account = store.account(&pair.second.id).unwrap().unwrap();
    assert_eq!(json!(account.account.overage), "possible");
}

/// As `ends_at_its_start`, but it says who is signed in as `client_says` set.
fn ends_at_its_start_as_told(core: &Core) -> Starts {
    let starts = Arc::new(Mutex::new(Vec::new()));
    let seen = starts.clone();
    let (program, _) = client(core);
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
            let home = home.map(PathBuf::from);
            if args == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let folder = home.clone().expect("an account's folder");
                let asked = fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(folder.join("asked"));
                std::io::Write::write_all(&mut asked.unwrap(), b".").unwrap();
                let method = fs::read_to_string(folder.join("auth-method")).unwrap();
                if method != "silent" {
                    let status = json!({"authMethod": method, "configDirectory": home});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
            } else if claude_answers::asked(&args) {
                claude_answers::answer(&ctx);
            } else {
                seen.lock().unwrap().push(home);
                ctx.exit(1);
            }
        }),
    );
    starts
}

/// The looks at which the recovery passed over this account because nobody said who is signed in.
fn passed_over(core: &Core, account: &Account) -> usize {
    let rows = format!(
        "recovery_history WHERE kind = 'waiting' AND reason = 'sign_in_unanswered'
         AND account_id = '{}'",
        account.id
    );
    usize::try_from(counted_rows(core, &rows)).unwrap()
}

/// Event: the client of the left account gives no answer at the announced time. The try that was
/// kept goes to the other account, which is asked in the same way, and fails there. The silence has
/// not used up the try of the account that was left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_left_account_is_passed_over_and_keeps_its_try() {
    for &way in unasked_ways() {
        eprintln!("ran: body of a silent left account, {way:?}");
        let (core, pair, worker, reset, _) =
            tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
        never_asked_by(&core, &pair.first, way);
        client_says(&pair.first, "silent");
        client_says(&pair.second, "claude.ai");
        tries_are_over(&core).await;
        let starts = ends_at_its_start_as_told(&core);
        assert_eq!(stored_reset(&core, &pair.first), Some(timestamp(reset)));
        let since = now();
        reset_comes(&core, reset);
        waits_for_an_answer(&core, since).await;
        tells(&core, "after");
        shows(&core, &pair, &worker, "a silent left account").await;
        assert_eq!(
            *starts.lock().unwrap(),
            [Some(pair.second.home.clone())],
            "{way:?}"
        );
        assert_eq!(questions(&pair.second), 1, "{way:?}");
        assert!(passed_over(&core, &pair.first) > 0, "{way:?}");
        assert_eq!(
            passed_over(&core, &pair.first),
            questions(&pair.first),
            "{way:?}"
        );
        works_again(&core);
        client_says(&pair.first, "claude.ai");
        under_lock(&core, || looks_again(&core));
        assert_resume(&last_launch(&core), &pair.first, &worker.launch);
    }
}

/// Event: the left account is silent, and the other one is paid by a key or silent too. Nothing is
/// started, and the recovery goes on waiting for an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_left_account_with_no_other_to_go_to_is_waited_for() {
    for &way in unasked_ways() {
        for second in ["api_key", "silent"] {
            eprintln!("ran: body of a silent left account, the second says {second}, {way:?}");
            let (core, pair, worker, reset) =
                ready_for_the_way_back(way, /* approve_copy_to_second */ true).await;
            client_says(&pair.first, "silent");
            client_says(&pair.second, second);
            let before = generations(&core, &worker);
            let since = now();
            reset_comes(&core, reset);
            waits_for_an_answer(&core, since).await;
            tells(&core, "after");
            shows(&core, &pair, &worker, second).await;
            // One question of each account at each look, and no start.
            for look in 1..=2 {
                if look == 2 {
                    one_more_look(&core).await;
                }
                assert!(core.launches.try_recv().is_err(), "{way:?} {second}");
                assert_eq!(generations(&core, &worker), before, "{way:?} {second}");
                let asked = (questions(&pair.first), questions(&pair.second));
                assert_eq!(asked, (look, look), "{way:?} {second}");
                assert_eq!(passed_over(&core, &pair.first), look, "{way:?} {second}");
                assert_eq!(passed_over(&core, &pair.second), 0, "{way:?} {second}");
            }
            client_says(&pair.first, "claude.ai");
            under_lock(&core, || looks_again(&core));
            assert_resume(&last_launch(&core), &pair.first, &worker.launch);
        }
    }
}

/// Event: a key pays for the account that was left and for the one where the move put the agent, and
/// only the clients know. Nothing is started, and each client is asked once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_on_both_accounts_known_only_to_the_clients_starts_nothing() {
    for &way in unasked_ways() {
        eprintln!("ran: body of two keys signed in outside, {way:?}");
        let (core, pair, worker, reset, _) =
            tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
        never_asked_by(&core, &pair.first, way);
        never_asked_by(&core, &pair.second, way);
        works_after_the_failed_tries(&core).await;
        client_says(&pair.first, "api_key");
        client_says(&pair.second, "api_key");
        let before = admitted(&core).len();
        // Woken in the middle of its look, the recovery would look once more and ask both again.
        let came = reset_comes(&core, reset);
        a_whole_pass(&core).await;
        eprintln!("ran: the reset came at {came}");
        let started = judged(&core, &pair.first).await;
        let (first, second) = (questions(&pair.first), questions(&pair.second));
        eprintln!("ran: two keys, {way:?}: asked {first} and {second}");
        tells(&core, "after");
        shows(&core, &pair, &worker, "two keys").await;
        let made = admitted(&core).split_off(before);
        assert!(made.is_empty(), "{way:?}: started on a key: {made:?}");
        assert!(started.is_none(), "{way:?}: started on a key");
        assert_eq!((first, second), (1, 1), "{way:?}");
    }
}

/// The last failed try as one whose client told its session before it died, so that a handover to
/// another client can read the talk: it reads the last generation alone, and only a told session.
/// The report of the first start, which did tell it, is taken over.
fn the_last_try_told_its_session(core: &Core, terminal: &Value) {
    let terminal = terminal["id"].as_str().unwrap();
    let said = "SELECT
                  (SELECT launch ->> '$.adapter.confirmation.Confirmed.transcript_path'
                   FROM generations WHERE terminal_id = ?1 ORDER BY n LIMIT 1),
                  (SELECT launch ->> '$.adapter.home'
                   FROM generations WHERE terminal_id = ?1 ORDER BY n DESC LIMIT 1)";
    let (told, home): (String, String) = core
        .db()
        .query_row(said, [terminal], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    // The move carried the talk into the folder of the account that it went to, under the same
    // name. A report from there names that file, and no file outside that folder counts.
    let name = PathBuf::from(told).file_name().unwrap().to_owned();
    let here = PathBuf::from(home)
        .join("projects")
        .join("team-fixture")
        .join(name);
    assert!(here.is_file(), "{here:?}");
    let taken = "UPDATE generations SET launch = json_set(generations.launch,
                   '$.adapter.binding.session', told.launch -> '$.adapter.binding.session',
                   '$.adapter.confirmation', told.launch -> '$.adapter.confirmation',
                   '$.adapter.confirmation.Confirmed.transcript_path', ?2)
                 FROM (SELECT launch FROM generations WHERE terminal_id = ?1
                       ORDER BY n LIMIT 1) AS told
                 WHERE generations.terminal_id = ?1
                   AND generations.n =
                     (SELECT max(n) FROM generations WHERE terminal_id = ?1)";
    let here = here.to_str().unwrap();
    let changed = under_lock(core, || core.db().execute(taken, [terminal, here]));
    // Judged without the lock: a panic under it takes the whole run of cases with it.
    assert_eq!(changed.unwrap(), 1);
}

/// Event: a key pays for the account that was left, and a Codex account is in the plan beside the two:
/// the choice takes it for the try that was kept. The choice has asked Codex itself, and the question
/// of Claude Code is not put to it. The case is about that choice and proves nothing about a key: it
/// stays green with the question off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kept_try_goes_to_a_codex_account_while_a_key_pays_for_the_left_one() {
    let (core, pair, worker, reset, _) =
        tries_spent_on_the_second_account(/* approve_copy_to_second */ true).await;
    never_asked_by(&core, &pair.first, Unasked::Rule);
    pack_git(&core, true);
    let codex_launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol", "gpt-6.1-terra"]);
    under_lock(&core, || codex.reading(&core, 20, now() + 300 * MINUTE));
    let three = [
        (&pair.first, Some(50)),
        (&pair.second, None),
        (&codex, None),
    ];
    plan(&core, &pair.project, &three, &[], true);
    works_after_the_failed_tries(&core).await;
    the_last_try_told_its_session(&core, &worker.terminal);
    assert_eq!(stored_reset(&core, &pair.first), Some(timestamp(reset)));
    client_says(&pair.first, "api_key");
    let came = past_reset(&core, reset, || {}).await;
    eprintln!("ran: the reset came at {came}");
    let started = codex_launches.recv_timeout(BOUND);
    tells(&core, "after");
    let elsewhere = core.launches.try_recv().ok().and_then(|launch| {
        let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
        home.map(OsStr::to_owned)
    });
    eprintln!(
        "ran: codex: started {}, Claude Code started on {elsewhere:?}",
        started.is_ok()
    );
    assert!(started.is_ok(), "no start on the Codex account");
    assert!(elsewhere.is_none());
}

/// The client's answer has aged by the time of the start, as behind a long wait for a launch lock:
/// nothing is started on it, and the client is asked again first.
async fn asked_again_before_the_start(core: &Core, pair: &Pair, worker: &Worker, reset: i64) {
    let aged = &crate::supervisor::duty::AGED;
    client_says(&pair.first, "claude.ai");
    aged.lock().unwrap().push(pair.first.id.clone());
    let tried = waiting(core).0;
    let since = now();
    reset_comes(core, reset);
    let refused =
        format!("recovery_history WHERE at >= {since} AND kind = 'waiting' AND reason = 'busy'");
    let until = Instant::now() + BOUND;
    while counted_rows(core, &refused) == 0 {
        if Instant::now() >= until {
            tells(core, "no refusal");
            let started = core.launches.try_recv().is_ok();
            panic!("waiting for the start that is not made; a launch: {started}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    two_looks(core).await;
    assert!(!aged.lock().unwrap().contains(&pair.first.id));
    shows(core, pair, worker, "an aged answer").await;
    // The start that is not made uses up no try.
    assert_eq!(waiting(core).0, tried);
    assert!(core.launches.try_recv().is_err());
    assert_eq!(questions(&pair.first), 1);
    under_lock(core, || looks_again(core));
    assert_resume(&last_launch(core), &pair.first, &worker.launch);
    assert_eq!(questions(&pair.first), 2);
}

/// Event: on the agent's own account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aged_answer_starts_nothing_in_a_new_core() {
    for &way in unasked_ways() {
        eprintln!("ran: body of an aged answer, new core, {way:?}");
        let (core, pair, worker, reset) = waiting_in_a_new_core(way).await;
        asked_again_before_the_start(&core, &pair, &worker, reset).await;
    }
}

/// Event: on the account that was left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aged_answer_starts_nothing_on_the_way_back() {
    for &way in unasked_ways() {
        eprintln!("ran: body of an aged answer, way back, {way:?}");
        let (core, pair, worker, reset) =
            ready_for_the_way_back(way, /* approve_copy_to_second */ true).await;
        asked_again_before_the_start(&core, &pair, &worker, reset).await;
    }
}

/// Event: the launch on the account that was left is refused as it is admitted, since a reading, the
/// plan or the account has changed after the choice. No try was made, so the recovery waits and the
/// next look chooses anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_admission_on_the_way_back_is_no_end_of_the_recovery() {
    let (mut all, mut expected) = (Vec::new(), Vec::new());
    for &way in unasked_ways() {
        for why in ["reading", "plan_changed", "account"] {
            eprintln!("ran: body of a refused admission, way back, {way:?}, {why}");
            let (core, pair, _worker, reset) =
                ready_for_the_way_back(way, /* approve_copy_to_second */ true).await;
            client_says(&pair.first, "claude.ai");
            let tried = waiting(&core).0;
            let refused = &crate::supervisor::duty::REFUSED;
            refused.lock().unwrap().push((pair.first.id.clone(), why));
            let looked = reset_comes(&core, reset);
            // The look has written what came of it: a later time to look, or the end.
            let judged = format!(
                "recovery_episodes WHERE (state = 'waiting' AND due_at > {looked})
                 OR closed_at IS NOT NULL"
            );
            wait("the judgement of a refused admission", || {
                let taken = !refused
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|one| one.0 == pair.first.id);
                (taken && counted_rows(&core, &judged) > 0).then_some(())
            })
            .await;
            tells(&core, why);
            let at_once = core.launches.try_recv().is_ok();
            let came = match waiting_now(&core) {
                Some((attempts, ..)) => {
                    under_lock(&core, || looks_again(&core));
                    let launch = last_launch(&core);
                    let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let first = home == Some(pair.first.home.as_os_str());
                    let added = attempts - tried;
                    format!("waits, tries added {added}, then a start on the first: {first}")
                }
                None => {
                    let last = "SELECT reason FROM recovery_history
                                WHERE kind = 'failed' ORDER BY seq DESC LIMIT 1";
                    let word: Option<String> =
                        core.db().query_row(last, [], |row| row.get(0)).unwrap();
                    format!("ended: {word:?}")
                }
            };
            all.push(format!("{way:?} {why}: at once {at_once}, {came}"));
            expected.push(format!(
                "{way:?} {why}: at once false, waits, tries added 0, then a start on the first: true"
            ));
        }
    }
    assert_eq!(all, expected, "{all:#?}");
}

/// The way back of the plan's own sign-in, to be run many times.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_way_back_control() {
    for &way in unasked_ways() {
        eprintln!("ran: body of the way back control, {way:?}");
        let (core, pair, worker, reset) =
            ready_for_the_way_back(way, /* approve_copy_to_second */ true).await;
        client_says(&pair.first, "claude.ai");
        eprintln!(
            "ran: the left account is {}, the second {}",
            pair.first.id, pair.second.id
        );
        let before = admitted(&core).len();
        let came = past_reset(&core, reset, || {}).await;
        eprintln!("ran: the reset came at {came}");
        let launch = last_launch(&core);
        tells(&core, "control");
        taken_back_by_the_time(&core, before, &pair.first);
        assert_resume(&launch, &pair.first, &worker.launch);
        two_looks(&core).await;
        let asked = questions(&pair.first);
        eprintln!("ran: {way:?}: taken back, asked {asked}");
        assert_eq!(asked, 1, "{way:?}");
    }
}

/// The recovery's episodes, with the count that the core keeps, and its history with every attempt.
fn tells(core: &Core, what: &str) {
    for (account, at, by_time, asked) in admitted(core) {
        eprintln!("ran: {what} start account={account} at={at} by_time={by_time} asked={asked}");
    }
    let db = core.db();
    let episodes = "SELECT json_object('id', id, 'opened', opened_at, 'closed', closed_at,
                        'state', state, 'attempts', attempts, 'wait', wait_reason, 'due', due_at,
                        'account', account_id)
                    FROM recovery_episodes ORDER BY opened_at";
    let history = "SELECT json_object('seq', seq, 'at', at, 'kind', kind, 'reason', reason,
                       'account', account_id, 'due', due_at, 'episode', episode_id)
                   FROM recovery_history ORDER BY seq";
    for (table, asked) in [("episode", episodes), ("history", history)] {
        let mut query = db.prepare(asked).unwrap();
        let rows = query.query_map([], |row| row.get::<_, String>(0)).unwrap();
        for row in rows {
            eprintln!("ran: {what} {table} {}", row.unwrap());
        }
    }
}

/// Event: an agent that adehq stopped at the project's share waits, and another account can be asked
/// for its limits. The stored reading of it shows room, of this moment, one minute old or four, and
/// the person has signed that account in with a key outside adehq since. A reading says nothing of
/// who pays: the client is asked, and nothing is started. By the plan that the client names the
/// agent goes on there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_with_room_takes_no_agent_to_an_account_that_a_key_pays() {
    if !require_probe() {
        return;
    }
    let (mut all, mut expected) = (Vec::new(), Vec::new());
    for ago in [0, MINUTE, 4 * MINUTE] {
        for method in ["api_key", "claude.ai"] {
            let (core, pair, worker, _) = stopped_with_nowhere_to_go(false).await;
            // What the client said at the registration is as old as the reading.
            core.service().accounts.proofs.age(ago);
            approve_claude_copy(&core, &pair.project, &[&pair.second]);
            client_says(&pair.second, method);
            under_lock(&core, || {
                pair.second.reading_at(&core, 20, far_reset(), now() - ago);
                looks_again(&core);
            });
            let mut started = wait("the question to the other account or a start there", || {
                if let Ok(launch) = core.launches.try_recv() {
                    return Some(Some(launch));
                }
                (questions(&pair.second) > 0).then_some(None)
            })
            .await;
            if started.is_none() {
                // Time for the start that follows the answer.
                tokio::time::sleep(Duration::from_secs(2)).await;
                started = core.launches.try_recv().ok();
            }
            let asked = questions(&pair.second);
            let times = usize::from(started.is_some());
            eprintln!(
                "ran: a reading with room, {ago} ms old, the client says {method}: {times} \
                 started, asked {asked}"
            );
            if let Some(launch) = started.filter(|_| method == "claude.ai") {
                assert_resume(&launch, &pair.second, &worker.launch);
            }
            all.push((ago, method, times, asked > 0));
            expected.push((ago, method, usize::from(method == "claude.ai"), true));
        }
    }
    assert_eq!(all, expected);
}

/// Event: the same agent, and the client of the other account says nothing of who is signed in. The
/// agent is not started there, its tab says that a sign-in is waited for, and the known reset of its
/// own account keeps the day from running in which nothing is known. The next look asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_other_account_is_asked_again_and_never_ends_the_recovery() {
    if !require_probe() {
        return;
    }
    let (core, pair, worker, _) = stopped_with_nowhere_to_go(false).await;
    client_says(&pair.second, "silent");
    under_lock(&core, || {
        pair.second.reading(&core, 20, far_reset());
        looks_again(&core);
    });
    wait("the wait for the sign-in", || {
        let (attempts, reason, due) = waiting_now(&core)?;
        (reason.as_deref() == Some("sign_in_check")).then(|| assert_eq!((attempts, due), (0, None)))
    })
    .await;
    assert!(questions(&pair.second) > 0);
    let day = "SELECT wait_started_at FROM recovery_episodes WHERE closed_at IS NULL";
    let day = (core.db()).query_row(day, [], |row| row.get::<_, Option<i64>>(0));
    assert_eq!(day.unwrap(), None, "the day in which nothing is known runs");
    assert!(core.launches.try_recv().is_err());

    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    client_says(&pair.second, "claude.ai");
    under_lock(&core, || looks_again(&core));
    let launch = (core.launches.recv_timeout(BOUND)).expect("the agent goes on");
    assert_resume(&launch, &pair.second, &worker.launch);
}
