//! The vendor's own full window alone does not stop an agent that nothing would bring back or
//! move (docs/contracts/accounts.md 5.1). A share and a ceiling that a person set, and an account
//! that could spend unasked, stop it as ever.
use super::*;

/// A worker on the first account of a plan with a second one, with a task in hand, that has ended
/// its turn and been quiet since. The lead sits on the second account.
struct Rested {
    core: Core,
    owner: Client,
    pair: Pair,
    started: Value,
    launch: Launch,
    work: Work,
    _lead: Lead,
    peer: Client,
}

async fn rested(moves: bool) -> Rested {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    rested_on(core, owner, pair, moves).await
}

async fn rested_on(core: Core, mut owner: Client, pair: Pair, moves: bool) -> Rested {
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], moves);
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    // Past the quiet time that a stop waits for.
    tokio::time::sleep(Duration::from_secs(3)).await;
    Rested {
        core,
        owner,
        pair,
        started,
        launch,
        work,
        _lead: lead,
        peer,
    }
}

impl Rested {
    /// Another agent used up the window of the account.
    fn full(&self) {
        self.pair
            .first
            .reading(&self.core, 100, now() + 60 * MINUTE);
    }

    async fn recovers(&mut self) {
        let recovery = json!({"role_id": self.started["role"]["id"], "on_reboot": false,
            "on_reset": true, "on_crash": false, "authority": "ade", "expect_revision": 0});
        ok(&self.owner.req("role.recovery.set", recovery).await);
    }

    fn set(&self, sql: &str, account: &Account) {
        under_lock(&self.core, || {
            assert_eq!(self.core.db().execute(sql, [&account.id]).unwrap(), 1);
        });
    }

    /// The gates of the project are looked at, and the agent runs on.
    async fn runs_on(&self) {
        let service = self.core.service();
        let scope = GateScope::Project(self.pair.project.clone());
        let look = move || service.pty.test_enforce_gate_scope(&service, scope);
        tokio::task::spawn_blocking(look).await.unwrap();
        let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
        let terminal = [self.started["terminal"]["id"].as_str()];
        let reason: Option<String> = self
            .core
            .db()
            .query_row(ended, terminal, |row| row.get(0))
            .unwrap();
        assert_eq!(reason, None);
        assert_no_launch(&self.core);
    }

    /// The worker begins a turn, and its limit refuses it.
    async fn refused(&mut self) {
        let terminal = self.started["terminal"].clone();
        let turn = [
            ("UserPromptSubmit", json!({"prompt": "Fix the build"})),
            ("StopFailure", json!({"error": "rate_limit"})),
        ];
        for (event, mut payload) in turn {
            payload["hook_event_name"] = json!(event);
            payload["session_id"] = json!(self.launch.session);
            payload["prompt_id"] = json!("turn");
            hook(&mut self.peer, &terminal, event, payload).await;
        }
        let window = json!({"used_percentage": 100,
            "resets_at": (now() + 60 * MINUTE) / 1_000});
        let payload = json!({"session_id": self.launch.session, "prompt_id": "turn",
            "rate_limits": {"five_hour": window}});
        let line = json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": terminal["id"], "generation": terminal["generation"],
            "source": "claude_statusline", "event": null, "payload": payload,
            "truncated": false, "payload_bytes": payload.to_string().len(),
        }});
        self.peer.send(&line).await;
        wait("the usage limit", || {
            let binding = &adapter(&self.core, &terminal)?["binding"];
            (binding["state"] == "at_limit" && binding["limit"]["kind"] == "usage_limit")
                .then_some(())
        })
        .await;
    }

    async fn stops(&self) {
        check_gates(&self.core, &self.pair.project);
        stopped(&self.core, &self.started["terminal"]).await;
    }
}

const NO_PROBE: &str = "NOTHING RAN: this system has no probe of Claude Code's limits";

/// What the core traces when it asks another account before a stop.
const ASKED: &str = "account.ready_asked";

/// A look at the project's gates on a thread of its own. What it returns waits for the end.
fn gates_on_a_thread(rest: &Rested) -> impl FnOnce() {
    let (service, project) = (rest.core.service(), rest.pair.project.clone());
    let runtime = tokio::runtime::Handle::current();
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _inside = runtime.enter();
        // Not `check_gates`, which hands the look to a thread of its own and returns at once.
        service
            .pty
            .test_enforce_gate_scope(&service, GateScope::Project(project));
        let _ = done.send(());
    });
    move || {
        ended
            .recv_timeout(BOUND)
            .expect("the look at the gates ends")
    }
}

const PAID: &str = "UPDATE accounts SET overage = 'possible' WHERE id = ?1";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_nothing_would_bring_back_is_not_stopped_at_the_vendors_window() {
    let rest = rested(false).await;
    rest.full();
    rest.runs_on().await;
}

/// Event: the agent comes back after a reset by its switch, and then the person holds the account
/// or pauses the project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_account_or_a_paused_project_brings_nobody_back() {
    for held in [true, false] {
        let mut rest = rested(false).await;
        rest.recovers().await;
        if held {
            hold(&rest.core, &rest.pair.project, &rest.pair.first).await;
        } else {
            rest.core.pause_project(&rest.pair.project);
        }
        rest.full();
        rest.runs_on().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_recovery_on_the_agent_is_stopped_and_raised_after_the_reset() {
    let mut rest = rested(false).await;
    rest.recovers().await;
    let reset = now() + 60 * MINUTE;
    rest.pair.first.reading(&rest.core, 100, reset);
    rest.stops().await;
    // Moved to now once the stop is seen, so that no slow machine can pass the reset before it.
    own_stops::reset_comes(&rest.core, reset);
    rest.pair.first.reading(&rest.core, 5, now() + 60 * MINUTE);
    let next = last_launch(&rest.core);
    assert_resume(&next, &rest.pair.first, &rest.launch);
}

/// The account that the agent stands on, with what the money rule reads of it.
pub(super) fn stands_on(core: &Core, terminal: &Value) -> (String, String, String) {
    let id = terminal["id"].as_str().unwrap();
    let ran = store(core).lock().unwrap().claude_account(id, 1);
    let account = ran.unwrap().unwrap().account_id;
    let of = "SELECT kind, overage FROM accounts WHERE id = ?1";
    let (kind, overage): (String, String) = core
        .db()
        .query_row(of, [&account], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    eprintln!("the agent stands on {account}: kind {kind}, overage {overage}");
    (account, kind, overage)
}

const UNKNOWN_OVERAGE: &str = "UPDATE accounts SET overage = 'unknown' WHERE id = ?1";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_and_unasked_spending_stop_the_agent_as_ever() {
    for (bound, gate, overage) in [
        ("share", "five_hour_share", "none"),
        ("ceiling", "ceiling", "none"),
        ("money", "vendor_limit", "possible"),
        // Unknown is not known to be off, so it is stopped as well.
        ("overage_unknown", "vendor_limit", "unknown"),
    ] {
        let rest = rested(false).await;
        let first = &rest.pair.first;
        match bound {
            "share" => {
                let accounts = [(first, Some(0)), (&rest.pair.second, None)];
                plan(&rest.core, &rest.pair.project, &accounts, &[], false);
            }
            "ceiling" => rest.set(
                "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1",
                first,
            ),
            "overage_unknown" => rest.set(UNKNOWN_OVERAGE, first),
            _ => rest.set(PAID, first),
        }
        let stands = (first.id.clone(), "subscription".into(), overage.into());
        assert_eq!(stands_on(&rest.core, &rest.started["terminal"]), stands);
        rest.full();
        rest.stops().await;
        let stopped = adapter(&rest.core, &rest.started["terminal"]).unwrap();
        assert_eq!(
            stopped["binding"]["gate_stop"]["gate"], gate,
            "{bound}: {stopped}"
        );
    }
}

/// The move of today stays where an account stands ready: no turn is refused first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_an_account_ready_the_agent_is_moved_before_its_next_turn() {
    let rest = rested(true).await;
    rest.pair
        .second
        .reading(&rest.core, 20, now() + 60 * MINUTE);
    rest.full();
    check_gates(&rest.core, &rest.pair.project);
    let next = last_launch(&rest.core);
    assert_resume(&next, &rest.pair.second, &rest.launch);
    assert_eq!(first_message(&next), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_account_ready_the_agent_is_not_stopped() {
    let whys = [
        "full",
        "unknown",
        "held",
        "signed_out",
        "paid",
        "paid_overflow",
        "overage_unknown",
        "overage_unknown_overflow",
    ];
    for why in whys {
        let rest = rested(true).await;
        let second = &rest.pair.second;
        let used = if why == "full" { 100 } else { 20 };
        second.reading(&rest.core, used, now() + 60 * MINUTE);
        match why {
            "unknown" => rest.set("DELETE FROM account_readings WHERE account_id = ?1", second),
            "held" => {
                hold(&rest.core, &rest.pair.project, second).await;
            }
            "signed_out" => rest.set(
                "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
                 WHERE id = ?1",
                second,
            ),
            "paid" => rest.set(PAID, second),
            // A place on the overflow list makes no paid account ready: the move would refuse it.
            "overage_unknown" => rest.set(UNKNOWN_OVERAGE, second),
            "paid_overflow" | "overage_unknown_overflow" => {
                let spends = if why == "paid_overflow" {
                    PAID
                } else {
                    UNKNOWN_OVERAGE
                };
                rest.set(spends, second);
                let first = [(&rest.pair.first, None)];
                plan(&rest.core, &rest.pair.project, &first, &[second], true);
            }
            _ => {}
        }
        let first = (
            rest.pair.first.id.clone(),
            "subscription".into(),
            "none".into(),
        );
        assert_eq!(stands_on(&rest.core, &rest.started["terminal"]), first);
        rest.full();
        rest.runs_on().await;
    }
}

/// Event: the only other account was read a while ago. It is asked before the stop, and its answer
/// decides. Without an answer it is not ready, since the move takes no old reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_with_an_old_reading_is_asked_before_the_stop() {
    if !has_a_probe() {
        eprintln!("{NO_PROBE}");
        return;
    }
    for answer in [Some(100), Some(20), None] {
        let (core, vendor, owner, pair) = with_pair(looks_often("")).await;
        let rest = rested_on(core, owner, pair, true).await;
        let second = &rest.pair.second;
        let reset = now() + 60 * MINUTE;
        five_hour(&rest.core, second, (20, reset), now() - 10 * MINUTE);
        if let Some(used) = answer {
            vendor.says(used, reset);
        }
        // What the accounts answered at their registration would count for a minute.
        rest.core.service().accounts.proofs.age(2 * MINUTE);
        let asked = vendor.asked_of(second);
        rest.full();
        if answer == Some(20) {
            check_gates(&rest.core, &rest.pair.project);
            let next = last_launch(&rest.core);
            assert_resume(&next, second, &rest.launch);
        } else {
            rest.runs_on().await;
        }
        assert!(vendor.asked_of(second) > asked, "{answer:?}");
    }
}

/// Event: nobody can ask the other account. It stands ready only as the move takes it, with a
/// reading that is still fresh.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_nobody_can_ask_is_ready_as_the_move_takes_it() {
    for age in [0, 10] {
        let rest = rested(true).await;
        let second = &rest.pair.second;
        fs::write(second.home.join("remote-settings.json"), "{}").unwrap();
        let reset = now() + 60 * MINUTE;
        five_hour(&rest.core, second, (20, reset), now() - age * MINUTE);
        rest.full();
        if age == 0 {
            check_gates(&rest.core, &rest.pair.project);
            let next = last_launch(&rest.core);
            assert_resume(&next, second, &rest.launch);
        } else {
            rest.runs_on().await;
        }
    }
}

/// Event: the account that looked ready is gone before the start there. The stop stays, and
/// nothing is promised.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_gone_at_the_choice_leaves_the_agent_stopped_with_no_time_promised() {
    let rest = rested(true).await;
    // A start on an account waits for that account's launch lock, taken before anything that a
    // look at the gates could act on.
    let launch_lock = rest.core.service().before_launch(&rest.pair.second.id);
    let held = launch_lock.lock().unwrap();
    rest.pair
        .second
        .reading(&rest.core, 20, now() + 60 * MINUTE);
    rest.full();
    let ends = gates_on_a_thread(&rest);
    let started = "SELECT COUNT(*) FROM generations WHERE terminal_id = ?1 AND n = 2";
    let terminal = [rest.started["terminal"]["id"].as_str()];
    wait_blocking("the start on the second account", || {
        let db = rest.core.db();
        db.query_row(started, terminal, |row| row.get::<_, i64>(0))
            .unwrap()
            == 1
    });
    fs::remove_dir_all(&rest.pair.second.home).unwrap();
    drop(held);
    ends();
    wait("the notice", || {
        (!rest.work.told(&rest.core).is_empty()).then_some(())
    })
    .await;
    let (ended, _) = recorded(&rest.core, &rest.work);
    // The record says the limit and when it ends, which promises no return of the agent.
    assert_eq!(ended["reason"], "at_limit", "{ended}");
    assert_eq!(ended["goes_on"], Value::Null, "{ended}");
    let told = rest.work.told(&rest.core);
    let letter = &told[0].1;
    assert!(letter.contains("Its usage limit is used up."), "{letter}");
    assert!(letter.contains(" Until "), "{letter}");
    assert!(
        !letter.contains("go on") && !letter.contains("goes on"),
        "{letter}"
    );
    assert_no_launch(&rest.core);
}

/// Event: with no account free the agent works on until its next turn is refused, and then stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_refused_with_no_account_free_stands_and_nothing_is_started() {
    let mut rest = rested(true).await;
    rest.pair
        .second
        .reading(&rest.core, 100, now() + 60 * MINUTE);
    rest.full();
    rest.runs_on().await;
    rest.refused().await;
    rest.runs_on().await;
}

/// Event: the person switches the plan's moves off while the other account is asked for the move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_is_switched_off_while_the_account_is_asked_stops_nobody() {
    if !has_a_probe() {
        eprintln!("{NO_PROBE}");
        return;
    }
    let (core, vendor, owner, pair) = with_pair(looks_often("")).await;
    let rest = rested_on(core, owner, pair, true).await;
    let second = &rest.pair.second;
    let reset = now() + 60 * MINUTE;
    five_hour(&rest.core, second, (20, reset), now() - 10 * MINUTE);
    vendor.says(20, reset);
    vendor.silent.store(true, Ordering::SeqCst);
    // What the accounts answered at their registration would count for a minute.
    rest.core.service().accounts.proofs.age(2 * MINUTE);
    rest.full();
    let ends = gates_on_a_thread(&rest);
    wait("the question", || {
        (traced(&rest.core, ASKED) > 0).then_some(())
    })
    .await;
    let accounts = [(&rest.pair.first, None), (second, None)];
    plan(&rest.core, &rest.pair.project, &accounts, &[], false);
    vendor.silent.store(false, Ordering::SeqCst);
    ends();
    // The look that asked has decided by now, and it stopped nobody.
    assert_eq!(traced(&rest.core, "account.gate_stop"), 0);
    rest.runs_on().await;
}

/// Event: a ceiling stops the agent whatever another account says, so none is asked first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_stops_the_agent_without_a_question_to_another_account() {
    if !has_a_probe() {
        eprintln!("{NO_PROBE}");
        return;
    }
    let (core, _vendor, owner, pair) = with_pair(looks_often("")).await;
    let rest = rested_on(core, owner, pair, true).await;
    let reset = now() + 60 * MINUTE;
    five_hour(
        &rest.core,
        &rest.pair.second,
        (20, reset),
        now() - 10 * MINUTE,
    );
    rest.core.service().accounts.proofs.age(2 * MINUTE);
    rest.set(
        "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1",
        &rest.pair.first,
    );
    rest.full();
    rest.stops().await;
    assert_eq!(traced(&rest.core, ASKED), 0);
}

/// Event: the switch is on, and no time could start the agent on an account that cannot be asked:
/// nobody told how it is signed in, or nobody named the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_no_time_could_start_is_not_stopped_at_the_vendors_window() {
    for untold in [true, false] {
        let mut rest = rested(false).await;
        rest.recovers().await;
        let first = &rest.pair.first;
        fs::write(first.home.join("remote-settings.json"), "{}").unwrap();
        if untold {
            rest.set(
                "UPDATE accounts SET sign_in = json_remove(sign_in, '$.method') WHERE id = ?1",
                first,
            );
            rest.full();
        } else {
            // One write: a look between the two would see the reset named.
            under_lock(&rest.core, || {
                first.reading(&rest.core, 100, now() + 60 * MINUTE);
                let unnamed = "UPDATE account_readings
                               SET reading = json_remove(reading, '$.windows[0].resets_at')
                               WHERE account_id = ?1";
                let changed = rest.core.db().execute(unnamed, [&first.id]);
                assert_eq!(changed.unwrap(), 1);
            });
        }
        eprintln!("ran: untold sign-in {untold}");
        rest.runs_on().await;
    }
}

/// Event: the announced time of the limit passes on an account that cannot be asked, and the
/// agent's switch is off. Whoever gave out the work hears that adehq did not try, and why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_one_who_gave_the_work_hears_why_adehq_did_not_try() {
    let mut rest = rested(false).await;
    rest.refused().await;
    fs::write(rest.pair.first.home.join("remote-settings.json"), "{}").unwrap();
    let terminal = rest.started["terminal"]["id"].clone();
    under_lock(&rest.core, || {
        let back = "UPDATE generations
                    SET launch = json_set(launch, '$.adapter.binding.state_since', ?2)
                    WHERE terminal_id = ?1";
        let since = timestamp(now() - 120 * MINUTE);
        let moved = rest
            .core
            .db()
            .execute(back, params![terminal.as_str(), since]);
        assert_eq!(moved.unwrap(), 1);
        let first = &rest.pair.first;
        first.reading_at(&rest.core, 100, now() - 30 * MINUTE, now() - 110 * MINUTE);
    });
    two_looks(&rest.core).await;
    rest.core.service().pty.age_reset_proofs(2 * MINUTE);
    two_looks(&rest.core).await;
    under_lock(&rest.core, || {
        let moved = "UPDATE assignment_generations SET started_at = ?2
                     WHERE assignment_id IN (SELECT id FROM task_assignments WHERE task_id = ?1)";
        let started = params![rest.work.task, now() - 60 * MINUTE];
        assert!(rest.core.db().execute(moved, started).unwrap() > 0);
    });
    let what = "Its limit was due to reset, but it did not go on. adehq did not try: restart after \
                a limit reset is off in the role's settings.";
    wait("the notice", || {
        let told = rest.work.told(&rest.core);
        told.iter().any(|one| one.1.contains(what)).then_some(())
    })
    .await;
    assert_no_launch(&rest.core);
}
