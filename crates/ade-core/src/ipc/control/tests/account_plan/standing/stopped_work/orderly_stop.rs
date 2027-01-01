//! What whoever gave out the work hears of an orderly stop of adehq itself, for an update for
//! example (docs/contracts/tasks.md 2.4 and 6.2). The agent ended with it, and the next start says
//! so once, with whether adehq starts the agent again.
use std::slice;

use super::own_stops::{far_reset, reset_comes};
use super::*;
use crate::pty::tests_hook::Gate;

mod after_reset;
mod drain;
mod failed_press;
mod silent_sign_in;

const ENDED: &str = "Its process ended and the task is not handed in.";
/// The agent ended with adehq's own stop and no return is set for it (ADE-1239).
const WITH_CORE: &str = "adehq itself stopped and ended its process. The task is not handed in, \
                         and nobody starts it again by itself.";
/// Whoever gave out the work may not start this agent.
const PERSON: &str = "A person has to start it.";
/// The recovery looks twenty times a second and watches an agent for ten minutes.
const WATCHES: &str = "recovery_confirm_ms = 5000\nrecovery_retry_ms = 10\nrecovery_tick_ms = 50\n";

/// The copy of the conversation that the move under way has made.
fn carried_copy(core: &Core, terminal: &str) -> String {
    let copy =
        "SELECT json_extract(carried, '$[0].path') FROM account_moves WHERE terminal_id = ?1";
    (core.db())
        .query_row(copy, [terminal], |row| row.get(0))
        .unwrap()
}

struct Team {
    lead: Lead,
    seat: Value,
    owner: Client,
    pair: Pair,
    core: Core,
}

impl Team {
    /// A lead on the second account.
    async fn of(config: &str) -> Self {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            config,
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (seat, launch) = core
            .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
            .await;
        Self {
            lead: Lead::of(&core, &pair.project, &seat, &launch).await,
            seat,
            owner,
            pair,
            core,
        }
    }

    /// A worker on the first account, with a task.
    async fn given(&mut self, key: &str) -> (Value, Launch, Work) {
        let (project, account) = (&self.pair.project, &self.pair.first.id);
        let (started, launch) = self
            .core
            .launch(&mut self.owner, project, account, key, "worker")
            .await;
        let work = self.lead.gives(&started).await;
        (started, launch, work)
    }

    /// The same, with its turn over.
    async fn works(&mut self, key: &str) -> (Role, Work) {
        let (started, launch, work) = self.given(key).await;
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&self.core, &terminal, &launch, false).await;
        idle(&self.core, &mut peer, &terminal, &launch).await;
        let role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        (role, work)
    }

    /// The core stops in order and starts again. It has told everything once it is ready.
    async fn restarts(&mut self) {
        self.core.restart();
        self.owner = self.core.owner().await;
    }

    /// The same, with a change of what is saved between the two.
    async fn restarts_after(&mut self, change: impl FnOnce(&Connection)) {
        let core = &mut self.core;
        let saved = core.db().path().unwrap().to_owned();
        stop_core(core);
        change(&Connection::open(saved).unwrap());
        let bin = core.root.path().canonicalize().unwrap().join("bin");
        let settings = core.program_files.as_deref();
        let next = core.machine.another_instance();
        let (service, thread) = Core::serve(next, &bin, settings, false, None);
        core.service = service;
        core.thread = Some(thread);
        self.owner = self.core.owner().await;
    }

    /// The core ends while its own work on this tab is held at the gate, and sees the end there.
    async fn ends_at(&mut self, gate: Arc<Gate>) {
        assert!(gate.parks_within(BOUND), "waiting for the stopped agent");
        let service = self.core.service.clone();
        let opens = thread::spawn(move || {
            let until = Instant::now() + BOUND;
            let ends = || {
                let service = service.upgrade();
                service.is_none_or(|service| service.pty.check_stopping().is_err())
            };
            while !ends() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            gate.open();
        });
        self.restarts().await;
        opens.join().unwrap();
    }
}

fn count(core: &Core, rows: &str) -> i64 {
    let count = format!("SELECT count(*) FROM {rows}");
    core.db()
        .query_row(&count, [], |row| row.get(0))
        .expect("a count")
}

/// One record, one row and one notice, with the time at which this generation ended.
#[track_caller]
fn told_as_ended(core: &Core, terminal: &Value, work: &Work, key: &str) {
    let (record, notice) = ended(core, terminal, work, key);
    work.told_once(core, &record, &notice);
}

fn ended_at(core: &Core, terminal: &Value) -> Option<i64> {
    let ended = "SELECT ended_at FROM generations WHERE terminal_id = ?1 AND n = ?2";
    let generation = params![terminal["id"].as_str(), terminal["generation"].as_i64()];
    core.db()
        .query_row(ended, generation, |row| row.get(0))
        .unwrap()
}

fn ended(core: &Core, terminal: &Value, work: &Work, key: &str) -> (Value, String) {
    let at = ended_at(core, terminal).expect("the agent has ended");
    let record = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at)});
    let what = format!("{WITH_CORE} {PERSON}");
    (record, work.notice(key, &what, at, None, at))
}

/// The same for an agent that a move of the core's own lost: its process had ended before the core
/// did, so the notice has the words of any exit.
#[track_caller]
fn told_as_lost(core: &Core, terminal: &Value, work: &Work, key: &str) {
    let at = ended_at(core, terminal).expect("the agent has ended");
    let record = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at)});
    work.told_once(core, &record, &work.notice(key, ENDED, at, None, at));
}

#[track_caller]
fn told_nothing(core: &Core, work: &Work) {
    stands_untold(core, work, &Value::Null);
}

/// This is on record, and it has neither a row nor a notice.
#[track_caller]
fn stands_untold(core: &Core, work: &Work, record: &Value) {
    assert_eq!(work.ended(core), *record);
    let (rows, told) = (work.rows(core), work.told(core));
    assert!(rows.is_empty() && told.is_empty(), "{rows:?} {told:?}");
}

/// The running core has told the person nothing. Its trace begins where it opens the store.
#[track_caller]
fn person_hears_nothing(core: &Core) {
    const NO_NOTICE: [&str; 6] = [
        "notifications.hook_unavailable",
        "notifications.report_consumed",
        "notifications.link_capture_failed",
        "notifications.delivery_queue_full",
        "notifications.desktop_failed",
        "notifications.telegram_failed",
    ];
    let trace = core.trace.0.lock().unwrap();
    let mut stages: Vec<_> = trace
        .iter()
        .rev()
        .filter_map(|event| match event.stage {
            Stage::Core(stage) => Some(stage),
            _ => None,
        })
        .take_while(|stage| *stage != "store.open")
        .collect();
    stages.retain(|stage| stage.starts_with("notifications.") && !NO_NOTICE.contains(stage));
    assert!(stages.is_empty(), "{stages:?}");
}

/// Event: adehq is updated while an agent works. The second start has nothing new to say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_ended_with_the_core_is_told_once_at_the_next_start() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    told_nothing(&team.core, &work);
    for _ in 0..2 {
        team.restarts().await;
        two_looks(&team.core).await;
        told_as_ended(&team.core, &role.terminal, &work, "worker");
        assert_eq!(count(&team.core, "recovery_drains"), 0);
        person_hears_nothing(&team.core);
    }
    assert_no_launch(&team.core);
}

/// Event: adehq is updated while a worker that the lead started works, and no return is set for the
/// worker. The lead hears that adehq's own stop ended it, that nobody starts it again, and the
/// command that does (ADE-1239).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_ended_with_the_core_and_is_not_brought_back_is_told_so_with_the_command() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (seat, lead_launch) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &pair.project, &seat, &lead_launch).await;
    let (mut hand, _) = core.capability(&lead_launch).await;
    let start = json!({"project_id": pair.project,
        "role": {"key": "worker", "title": "worker"}, "client": "claude_code",
        "account_id": pair.first.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    let answer = hand.mutation("agent.start", start, Uuid::now_v7()).await;
    let started = ok(&answer).clone();
    let launch = last_launch(&core);
    let work = lead.gives(&started).await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&core, &terminal, &launch, false).await;
    idle(&core, &mut peer, &terminal, &launch).await;
    let mut team = Team {
        lead,
        seat,
        owner,
        pair,
        core,
    };
    told_nothing(&team.core, &work);
    let what = format!("{WITH_CORE} To start it: `ade role relaunch worker --resume`.");
    for _ in 0..2 {
        team.restarts().await;
        two_looks(&team.core).await;
        let at = ended_at(&team.core, &terminal).expect("the agent has ended");
        let record = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at)});
        work.told_once(
            &team.core,
            &record,
            &work.notice("worker", &what, at, None, at),
        );
        assert_eq!(count(&team.core, "recovery_episodes"), 0);
        person_hears_nothing(&team.core);
    }
    assert_no_launch(&team.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_open_task_of_a_lead_gives_one_notice_and_one_that_is_handed_in_none() {
    let mut team = Team::of("").await;
    let (first, one) = team.works("first").await;
    let (second, two) = team.works("second").await;
    let (_, launch, handed_in) = team.given("third").await;
    let (mut third, _) = team.core.capability(&launch).await;
    let hand_in = json!({"task_id": handed_in.task, "result": "ready", "summary": "Counted",
        "report": "There are seven rows."});
    ok(&third.mutation("task.return", hand_in, Uuid::now_v7()).await);
    for _ in 0..2 {
        team.restarts().await;
        told_as_ended(&team.core, &first.terminal, &one, "first");
        told_as_ended(&team.core, &second.terminal, &two, "second");
        told_nothing(&team.core, &handed_in);
        let stops = "messages WHERE json_extract(notice, '$.event') = 'worker_stopped'";
        assert_eq!(count(&team.core, stops), 2);
        person_hears_nothing(&team.core);
    }
}

/// The second restart comes while the recovery still watches the agent: that is the same stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_comes_back_is_told_once_as_one_that_goes_on() {
    let mut team = Team::of(WATCHES).await;
    let (role, work) = team.works("worker").await;
    allow(&mut team.owner, &role, "ade", &["reboot"], 0).await;
    let mut peers = Vec::new();
    for generation in [2, 3] {
        team.restarts().await;
        told_that_it_goes_on(&team.core, &work, "worker");
        let launch = last_launch(&team.core);
        assert_resume(&launch, &team.pair.first, &role.launch);
        let terminal = json!({"id": role.terminal["id"], "generation": generation});
        let mut peer = verified_claude(&team.core, &terminal, &launch, true).await;
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Go on",
            "session_id": launch.session});
        hook(&mut peer, &terminal, "UserPromptSubmit", prompt).await;
        let watched = format!(
            "recovery_episodes WHERE state = 'watching' AND target_generation = {generation}"
        );
        wait("the watch of the recovery", || {
            (count(&team.core, &watched) == 1).then_some(())
        })
        .await;
        // Its turn is over before the next stop. With an open one it would stand after that, which
        // is a stop of its own (`resumed_idle`).
        wait("a moment after the prompt", || {
            let prompted = adapter(&team.core, &terminal)?["last_prompt_submit"].as_i64()?;
            (now() > prompted).then_some(())
        })
        .await;
        let over = json!({"hook_event_name": "Stop", "session_id": launch.session,
            "background_tasks": []});
        hook(&mut peer, &terminal, "Stop", over).await;
        wait("the end of the turn", || {
            (!adapter(&team.core, &terminal)?["last_stop"].is_null()).then_some(())
        })
        .await;
        peers.push(peer);
        assert_eq!(work.ended(&team.core), Value::Null);
        assert_eq!(count(&team.core, "recovery_episodes"), 1);
    }
    told_that_it_goes_on(&team.core, &work, "worker");
    assert_no_launch(&team.core);
}

/// Who brings the one role of this core back.
fn brought_back_by(core: &Core, authority: &str) {
    let writer = "UPDATE role_recovery SET authority = ?1";
    assert_eq!(core.db().execute(writer, [authority]).unwrap(), 1);
}

/// An integrated duty asks for the start itself. After any other exit its recovery counts too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_a_duty_brings_back_is_told_once_as_one_that_goes_on() {
    let mut team = Team::of(WATCHES).await;
    let (role, work) = team.works("worker").await;
    allow(&mut team.owner, &role, "ade", &["reboot"], 0).await;
    brought_back_by(&team.core, "duty");
    for _ in 0..2 {
        team.restarts().await;
        two_looks(&team.core).await;
        told_that_it_goes_on(&team.core, &work, "worker");
        assert_eq!(work.rows(&team.core), [work.ended(&team.core)]);
        assert_eq!(count(&team.core, "recovery_episodes"), 1);
    }
    assert_no_launch(&team.core);
}

/// Event: the power goes right after a start has told the stop. The next start reads the same
/// intents of the orderly stop again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_is_cut_after_the_telling_tells_and_starts_nothing_twice() {
    let mut team = Team::of(WATCHES).await;
    let (role, work) = team.works("worker").await;
    allow(&mut team.owner, &role, "ade", &["reboot"], 0).await;
    // The duty does not ask yet, so the agent stays down. Without an account the recovery would
    // tell a stop of its own (`no_account`).
    brought_back_by(&team.core, "duty");
    team.restarts().await;
    told_that_it_goes_on(&team.core, &work, "worker");
    let terminal = role.terminal["id"].as_str().unwrap();
    team.restarts_after(|saved| {
        let intent = "INSERT INTO recovery_drains (terminal_id, generation, recorded_at, at_limit)
                      VALUES (?1, 1, ?2, 0)";
        assert_eq!(saved.execute(intent, params![terminal, now()]).unwrap(), 1);
    })
    .await;
    told_that_it_goes_on(&team.core, &work, "worker");
    assert_eq!(work.rows(&team.core), [work.ended(&team.core)]);
    assert_eq!(count(&team.core, "recovery_drains"), 0);
    assert_eq!(count(&team.core, "recovery_episodes"), 1);
    assert_no_launch(&team.core);

    brought_back_by(&team.core, "ade");
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.first, &role.launch);
    let next = json!({"id": role.terminal["id"], "generation": 2});
    let _peer = verified_claude(&team.core, &next, &launch, true).await;
    wait("the watch of the recovery", || {
        (count(&team.core, "recovery_episodes WHERE state = 'watching'") == 1).then_some(())
    })
    .await;
    assert_eq!(count(&team.core, "recovery_episodes"), 1);
    assert_no_launch(&team.core);
}

/// The agent ended with the core at a limit whose reset is known. That stop has been told, and only
/// the recovery goes on with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_told_at_its_limit_is_told_again_only_when_nobody_goes_on_with_it_now() {
    for recovers in [true, false] {
        let mut team = Team::of("").await;
        // No check of the account stops the agent before the core does.
        team.core.service().pty.test_queue_turn_gates();
        let accounts = [(&team.pair.first, None), (&team.pair.second, None)];
        plan(&team.core, &team.pair.project, &accounts, &[], false);
        let (started, launch, work) = team.given("worker").await;
        let mut role = Role::reaches_its_limit(&team.core, &started, launch).await;
        if recovers {
            allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
        }
        let session = &role.launch.session;
        let shown = json!({"session_id": session, "prompt_id": "fixture-limit", "rate_limits":
            {"five_hour": {"used_percentage": 100, "resets_at": now() / 1000 + 3600}}});
        let status = json!({"t": "ntf", "op": "adapter.report", "args": {
            "terminal_id": role.terminal["id"], "generation": 1, "source": "claude_statusline",
            "event": null, "payload": shown, "truncated": false,
            "payload_bytes": shown.to_string().len()}});
        role.peer.send(&status).await;
        wait("the limit on the work", || {
            (work.told(&team.core).len() == 1).then_some(())
        })
        .await;
        let limit = work.ended(&team.core);
        assert_eq!(limit["reason"], "at_limit", "{limit}");
        let goes_on = if recovers { json!(true) } else { Value::Null };
        assert_eq!(limit["goes_on"], goes_on, "{limit}");
        for _ in 0..2 {
            team.restarts().await;
            let told = work.told(&team.core);
            assert_eq!(work.ended(&team.core), limit);
            assert_eq!(work.rows(&team.core), slice::from_ref(&limit));
            assert_eq!(told.len(), 1, "{told:?}");
            // The recovery has read that the agent stood at its limit.
            let resets = "recovery_episodes WHERE cause = 'reset' AND closed_at IS NULL";
            assert_eq!(count(&team.core, resets), i64::from(recovers));
            person_hears_nothing(&team.core);
        }
        assert_no_launch(&team.core);
    }
}

/// A turn that had ended is the same stop with its process gone. A wait of the tab ended with the
/// process, and so did a promise that only the running core could keep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_on_record_is_told_anew_only_when_it_ended_with_the_process() {
    let mut team = Team::of("").await;
    let known = [
        ("turn_ended", "turn_report", false),
        ("turn_failed", "turn_error", false),
        ("signed_out", "turn_error", false),
        ("refused", "turn_error", false),
        ("at_limit", "adapter_state", false),
        ("no_account", "adapter_state", false),
    ];
    let over = [
        ("needs_answer", "adapter_state", false),
        ("needs_approval", "adapter_state", false),
        ("limit_reset", "adapter_state", false),
        ("resumed_idle", "adapter_state", false),
        ("start_unconfirmed", "adapter_state", false),
        ("at_limit", "adapter_state", true),
        ("no_account", "adapter_state", true),
    ];
    let mut agents = Vec::new();
    for (n, (reason, evidence, goes_on)) in known.into_iter().chain(over).enumerate() {
        let key = format!("worker-{n}");
        let (role, work) = team.works(&key).await;
        let mut record = json!({"reason": reason, "evidence": evidence, "at": timestamp(now())});
        if goes_on {
            record["goes_on"] = json!(true);
        }
        agents.push((key, role, work, record, n >= known.len()));
    }
    // A running core looks at its agents, and takes back a record that nothing in the tab bears out.
    team.restarts_after(|saved| {
        for (_, _, work, record, _) in &agents {
            let recorded = "UPDATE task_assignments SET worker_ended = ?2
                 WHERE task_id = ?1 AND purpose = 'work'";
            let recorded = saved.execute(recorded, params![work.task, record.to_string()]);
            assert_eq!(recorded.unwrap(), 1);
        }
    })
    .await;
    for _ in 0..2 {
        for (key, role, work, record, told) in &agents {
            if *told {
                told_as_ended(&team.core, &role.terminal, work, key);
            } else {
                stands_untold(&team.core, work, record);
            }
        }
        team.restarts().await;
    }
}

/// Event: an update comes just as adehq takes an agent back to its earlier account. The client has
/// stopped there and has not started here, so the core's stop finds nothing that runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_way_back_ends_with_the_core_is_told_once_at_the_next_start() {
    way_back_ends_with_the_core(
        false, /* approve_copy_to_second */ true, /* approve_copy_to_first */ true,
    )
    .await;
}

/// The earlier account cannot take the session, so a new one is to go on from its record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_way_back_in_a_new_session_ends_with_the_core_is_told_once() {
    way_back_ends_with_the_core(
        true, /* approve_copy_to_second */ true, /* approve_copy_to_first */ false,
    )
    .await;
}

async fn way_back_ends_with_the_core(
    in_a_new_session: bool,
    approve_copy_to_second: bool,
    approve_copy_to_first: bool,
) {
    let mut team = Team::of("").await;
    let reset = far_reset();
    if approve_copy_to_second {
        approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    }
    let (started, away, mut peer) =
        move_at_gate(&team.core, &mut team.owner, &team.pair, reset).await;
    if approve_copy_to_first {
        approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.first]);
    }
    let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
    let mut listening = wait_for_dispatch(&team.core, &started, &away).await;
    let work = team.lead.gives(&started).await;
    read_dispatch(
        &team.core,
        &started,
        &mut listening,
        &work.task,
        "Count the rows",
    )
    .await;
    let reset = reset_comes(&team.core, reset);
    reset_window(&team.core, &team.pair.first, reset).await;
    observe_clear(&team.core, &team.pair).await;
    if in_a_new_session {
        pack_git(&team.core, true);
        let sessions = team.pair.first.home.join("projects/team-fixture");
        let other = sessions.join(format!("{}.jsonl", away.session));
        fs::write(other, b"another history\n").unwrap();
    }
    let id = terminal["id"].as_str().unwrap();
    let between = team.core.service().pty.park_restart_of(id);
    report_idle(&mut peer, &terminal, &away).await;
    wait("the idle boundary or the way back", || {
        let idle = adapter(&team.core, &terminal)
            .is_some_and(|state| !state["binding"]["idle_confirmed_at"].is_null());
        (idle || ended_at(&team.core, &terminal).is_some()).then_some(())
    })
    .await;
    check_gates(&team.core, &team.pair.project);
    team.ends_at(between).await;
    let failed = "role_handovers WHERE phase = 'failed' AND from_generation = 2";
    if in_a_new_session {
        assert_eq!(move_states(&team.core, &terminal), ["done"]);
        assert_eq!(count(&team.core, failed), 1);
    } else {
        assert_eq!(move_states(&team.core, &terminal), ["done", "failed"]);
        assert_eq!(count(&team.core, failed), 0);
    }
    for _ in 0..2 {
        told_as_lost(&team.core, &terminal, &work, "worker");
        person_hears_nothing(&team.core);
        team.restarts().await;
    }
    assert_no_launch(&team.core);
}

/// The same cut in a start that somebody ordered. They know of it, and the lead hears nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordered_start_that_ends_with_the_core_tells_the_lead_nothing() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    let order = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0,
        "session": "resume", "account_id": team.pair.second.id});
    let id = role.terminal["id"].as_str().unwrap();
    let between = team.core.service().pty.park_restart_of(id);
    let mut person = team.core.owner().await;
    let pressed = tokio::spawn(async move {
        person
            .mutation("agent.relaunch", order, Uuid::now_v7())
            .await
    });
    team.ends_at(between).await;
    pressed.abort();
    assert_eq!(move_states(&team.core, &role.terminal), ["failed"]);
    told_nothing(&team.core, &work);
    assert_no_launch(&team.core);
}

/// Event: the person closes the window, and their agents stop with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_the_person_closes_tells_the_lead_nothing() {
    let mut team = Team::of("").await;
    let (_role, work) = team.works("worker").await;
    let stops = stop(&team.seat);
    ok(&team
        .owner
        .mutation("agent.stop", stops, Uuid::now_v7())
        .await);
    let close = "core.prepare_window_close";
    let closed = team.owner.mutation(close, json!({}), Uuid::now_v7()).await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
    assert_eq!(ok(&closed)["stopped"].as_array().unwrap().len(), 1);
    team.restarts().await;
    told_nothing(&team.core, &work);
}

/// An agent that such a close leaves running ends with the core, and the core leaves no intent of
/// its own for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_ended_with_the_core_without_its_intent_tells_the_lead_nothing() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    team.restarts_after(|saved| {
        // The lead's and the worker's.
        let intents = saved.execute("DELETE FROM recovery_drains", []);
        assert_eq!(intents.unwrap(), 2);
    })
    .await;
    assert!(ended_at(&team.core, &role.terminal).is_some());
    told_nothing(&team.core, &work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_starts_the_moved_agent_before_it_reports_idle() {
    dispatch_after_move(DispatchAfterMove::Owner).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatch_starts_the_moved_agent_after_it_reports_idle() {
    dispatch_after_move(DispatchAfterMove::Rested).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leads_dispatch_starts_the_moved_agent_before_it_reports_idle() {
    dispatch_after_move(DispatchAfterMove::Lead).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_takes_the_dispatch_to_the_silently_moved_agent() {
    dispatch_after_move(DispatchAfterMove::OpenWait).await;
}

enum DispatchAfterMove {
    Owner,
    Rested,
    Lead,
    OpenWait,
}

async fn wait_for_dispatch(core: &Core, worker: &Value, launch: &Launch) -> Client {
    let (mut listening, _) = core.capability(launch).await;
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": 60_000});
    listening
        .send(&json!({"t": "req", "id": 1, "op": "event.wait", "args": args}))
        .await;
    let role = worker["role"]["id"].as_str().unwrap();
    let terminal = worker["terminal"]["id"].as_str().unwrap();
    let service = core.service();
    wait("the moved worker's mail wait", || {
        service
            .mail
            .waits
            .takes_mail_now(role, terminal, 2)
            .then_some(())
    })
    .await;
    listening
}

async fn read_dispatch(
    core: &Core,
    worker: &Value,
    listening: &mut Client,
    task: &str,
    title: &str,
) {
    let answer = listening.read().await;
    let letters = ok(&answer)["messages"].as_array().unwrap();
    assert_eq!(letters.len(), 1, "{answer}");
    assert_eq!(letters[0]["task_id"], task, "{answer}");
    assert_eq!(letters[0]["notice"]["event"], "dispatched", "{answer}");
    assert!(
        letters[0]["text"].as_str().unwrap().contains(title),
        "{answer}"
    );
    let terminal = worker["terminal"]["id"].as_str().unwrap();
    let service = core.service();
    wait("the end of the mail wait", || {
        service
            .mail
            .waits
            .calls(terminal, 2)
            .is_empty()
            .then_some(())
    })
    .await;
}

async fn dispatch_after_move(scene: DispatchAfterMove) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, lead) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
        .await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let (worker, launch, mut peer) = move_at_gate(&core, &mut owner, &pair, far_reset()).await;
    let terminal = json!({"id": worker["terminal"]["id"], "generation": 2});
    let state = adapter(&core, &terminal).expect("the moved adapter");
    assert!(state["binding"]["idle_confirmed_at"].is_null(), "{state}");
    assert_eq!(state["prompt_passed"], false, "{:?}", launch.args);
    if matches!(scene, DispatchAfterMove::Rested) {
        idle(&core, &mut peer, &terminal, &launch).await;
    }
    let mut listening = if matches!(scene, DispatchAfterMove::OpenWait) {
        Some(wait_for_dispatch(&core, &worker, &launch).await)
    } else {
        None
    };
    let mut dispatcher = if matches!(scene, DispatchAfterMove::Lead) {
        core.capability(&lead).await.0
    } else {
        owner
    };
    let title = "Count the rows after the account move";
    let task = dispatcher
        .mutation(
            "task.create",
            json!({"project_id": pair.project, "kind": "research", "title": title}),
            Uuid::now_v7(),
        )
        .await;
    let task_id = ok(&task)["task"]["id"].as_str().unwrap();
    let response = dispatcher
        .mutation(
            "task.dispatch",
            json!({
                "task_id": task_id,
                "to": {"kind": "role", "role_id": worker["role"]["id"]},
                "purpose": "work",
            }),
            Uuid::now_v7(),
        )
        .await;
    let receipt = ok(&response);
    if let Some(wait) = &mut listening {
        assert!(receipt["assignment_id"].is_string(), "{receipt}");
        assert!(receipt["queued_dispatch"].is_null(), "{receipt}");
        assert!(receipt["unread_dispatch"].is_null(), "{receipt}");
        read_dispatch(&core, &worker, wait, task_id, title).await;
        assert_no_launch(&core);
        assert!(terminal_generation(&core, &terminal, 2).is_some());
        return;
    }
    assert!(receipt["queued_dispatch"].is_object(), "{receipt}");
    let started = last_launch(&core);
    assert_eq!(started.session, launch.session);
    assert!(
        started.args.iter().any(|arg| arg.contains(title)),
        "{:?}",
        started.args
    );
    wait("the brief's generation", || {
        terminal_generation(&core, &terminal, 3)
    })
    .await;
    let assignments =
        "SELECT count(*) FROM task_assignments WHERE task_id = ?1 AND purpose = 'work'";
    let given: i64 = core
        .db()
        .query_row(assignments, [task_id], |row| row.get(0))
        .unwrap();
    assert_eq!(given, 1);
    let role = worker["role"]["id"].as_str().unwrap();
    let notices = "SELECT count(*) FROM messages WHERE task_id = ?1 AND to_role_id = ?2
                   AND json_extract(notice, '$.event') = 'dispatched'";
    let letters: i64 = core
        .db()
        .query_row(notices, [task_id, role], |row| row.get(0))
        .unwrap();
    assert_eq!(letters, 0, "a dispatch letter accompanied the brief");
    assert_no_launch(&core);
}
