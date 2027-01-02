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
    wait_for_dispatch_at(core, worker, launch, 2).await
}

async fn wait_for_dispatch_at(
    core: &Core,
    worker: &Value,
    launch: &Launch,
    generation: u64,
) -> Client {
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
            .takes_mail_now(role, terminal, generation)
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
    read_dispatch_at(core, worker, listening, task, title, 2).await;
}

async fn read_dispatch_at(
    core: &Core,
    worker: &Value,
    listening: &mut Client,
    task: &str,
    title: &str,
    generation: u64,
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
            .calls(terminal, generation)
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

/// ADE-1250. The core makes the first move and the fixture reports only SessionStart on
/// the second account. Keep periodic checks out of the interval between the plan edit
/// and dispatch, then run the real gate for this tab.
struct Removal {
    core: Core,
    owner: Client,
    pair: Pair,
    worker: Value,
    terminal: Value,
    launch: Launch,
    peer: Client,
}

struct RemovalCheck(Arc<Gate>);

impl Drop for RemovalCheck {
    fn drop(&mut self) {
        self.0.open();
    }
}

impl Removal {
    async fn moved(with_lead: bool) -> (Self, Option<(Value, Client)>) {
        let core = looks_often("recovery_retry_ms = 100\n");
        Self::moved_in(core, with_lead).await
    }

    async fn moved_in(core: Core, with_lead: bool) -> (Self, Option<(Value, Client)>) {
        let service = core.service();
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        // The lead starts before the first account fills. Only the worker loses its account.
        let lead = if with_lead {
            let (seat, launch) = core
                .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
                .await;
            Some((seat["role"]["id"].clone(), core.capability(&launch).await.0))
        } else {
            None
        };
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        pack_git(&core, true);
        let (worker, launch, peer) = move_at_gate(&core, &mut owner, &pair, far_reset()).await;
        let terminal = json!({"id":worker["terminal"]["id"], "generation":2});
        let scene = Self {
            core,
            owner,
            pair,
            worker,
            terminal,
            launch,
            peer,
        };
        scene.assert_silent();
        (scene, lead)
    }

    fn id(&self) -> &str {
        self.terminal["id"].as_str().unwrap()
    }

    fn assert_silent(&self) {
        let state = adapter(&self.core, &self.terminal).unwrap();
        assert_eq!(state["binding"]["state"], "waiting_input", "{state}");
        assert_eq!(
            state["binding"]["session"]["verification"], "verified",
            "{state}"
        );
        assert_eq!(state["prompt_passed"], false, "{state}");
        assert!(state["binding"]["idle_confirmed_at"].is_null(), "{state}");
        let db = store(&self.core);
        assert!(
            !self
                .core
                .service()
                .pty
                .claude_account_idle(&db.lock().unwrap(), &self.pair.second.id)
                .unwrap()
        );
        assert_no_launch(&self.core);
    }

    fn remove(&self, moves: bool) {
        plan(
            &self.core,
            &self.pair.project,
            &[(&self.pair.first, None)],
            &[],
            moves,
        );
    }

    /// A third account has no earlier departure or reset holding it back.
    async fn other(&mut self, used: u8) -> Account {
        let other = Account::register(
            &self.core,
            &mut self.owner,
            "other",
            AccountClient::ClaudeCode,
            false,
        )
        .await;
        other.reading(&self.core, used, far_reset());
        plan(&self.core, &self.pair.project, &[(&other, None)], &[], true);
        approve_claude_copy(&self.core, &self.pair.project, &[&other]);
        other
    }

    fn check(&self) {
        let service = self.core.service();
        service
            .pty
            .test_enforce_gate_scope(&service, GateScope::Terminal(self.id().into()));
    }

    fn pending(&self) {
        self.check();
        assert!(terminal_generation(&self.core, &self.terminal, 2).is_some());
        assert!(crate::pty::tests_hook::gate_pending(
            &self.core.service().pty,
            self.id(),
            2
        ));
        assert!(self.core.machine.identity_of(self.launch.pid).is_some());
        let state = adapter(&self.core, &self.terminal).unwrap();
        assert!(state["binding"]["gate_stop"].is_null(), "{state}");
        assert!(state["binding"]["idle_confirmed_at"].is_null(), "{state}");
        assert_eq!(move_states(&self.core, &self.terminal), ["done"]);
        assert_no_launch(&self.core);
    }

    fn stopped(&self) {
        self.check();
        self.assert_stopped();
    }

    fn assert_stopped(&self) {
        assert!(
            ended_at(&self.core, &self.terminal).is_some(),
            "removal must stop the silent generation: {}",
            adapter(&self.core, &self.terminal).unwrap()
        );
        let state = adapter(&self.core, &self.terminal).unwrap();
        assert_eq!(state["removed_from_plan"], true, "{state}");
        assert!(state["binding"]["idle_confirmed_at"].is_null(), "{state}");
        assert!(state["binding"]["gate_stop"].is_null(), "{state}");
    }

    async fn dispatch(&mut self, lead: Option<&mut Client>) -> Value {
        let dispatcher = lead.unwrap_or(&mut self.owner);
        let created = dispatcher
            .mutation(
                "task.create",
                json!({
                    "project_id":self.pair.project,"kind":"research","title":"Count the rows"
                }),
                Uuid::now_v7(),
            )
            .await;
        let task = &ok(&created)["task"]["id"];
        let op = Uuid::now_v7();
        let response = dispatcher
            .mutation(
                "task.dispatch",
                json!({
                    "task_id":task,"purpose":"work","note":REMOVAL_BRIEF,
                    "to":{"kind":"role","role_id":self.worker["role"]["id"]}
                }),
                op,
            )
            .await;
        let receipt = ok(&response);
        let queued = &receipt["queued_dispatch"];
        assert!(
            queued.is_object(),
            "removal must queue the request: {receipt}"
        );
        assert_eq!(queued["op_id"], op.to_string(), "{receipt}");
        assert_eq!(queued["state"], "queued", "{receipt}");
        assert_eq!(queued["reason"], "author_running", "{receipt}");
        assert!(receipt["assignment_id"].is_null(), "{receipt}");
        assert!(receipt["unread_dispatch"].is_null(), "{receipt}");
        self.no_letter(task);
        queued.clone()
    }

    fn no_letter(&self, task: &Value) {
        let letters: i64 = self
            .core
            .db()
            .query_row(
                "SELECT count(*) FROM messages WHERE task_id = ?1 AND to_role_id = ?2
             AND json_extract(notice, '$.event') = 'dispatched'",
                params![task.as_str(), self.worker["role"]["id"].as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            letters, 0,
            "a dispatch letter accompanied the queued request"
        );
    }

    async fn entry(&mut self, queued: &Value, state: &str) {
        self.assignment(queued, state).await;
        self.no_letter(&queued["task_id"]);
    }

    async fn assignment(&mut self, queued: &Value, state: &str) {
        let task = &queued["task_id"];
        let detail = self
            .owner
            .req("task.get", json!({"task":{"task_id":task}}))
            .await;
        let record = &ok(&detail)["task"];
        let entry = &record["queued_dispatches"][0];
        assert_eq!(entry["op_id"], queued["op_id"], "{detail}");
        assert_eq!(entry["dispatcher"], queued["dispatcher"], "{detail}");
        assert_eq!(entry["state"], state, "{detail}");
        let work: Vec<_> = record["assignments"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|one| one["purpose"] == "work")
            .collect();
        if state == "queued" {
            assert!(work.is_empty(), "{detail}");
            assert!(entry["assignment_id"].is_null(), "{detail}");
        } else {
            assert_eq!(work.len(), 1, "{detail}");
            assert_eq!(work[0]["id"], entry["assignment_id"], "{detail}");
        }
    }

    /// Count every stop notice for this task, including one addressed to the wrong role.
    fn notices(&self, queued: &Value) -> Vec<(String, Value)> {
        let db = self.core.db();
        let mut rows = db
            .prepare(
                "SELECT to_role_id, notice FROM messages WHERE task_id = ?1
             AND json_extract(notice, '$.event') = 'worker_stopped'",
            )
            .unwrap();
        rows.query_map([queued["task_id"].as_str()], |row| {
            let notice: String = row.get(1)?;
            Ok((row.get(0)?, serde_json::from_str(&notice).unwrap()))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    async fn held(&mut self, queued: &Value) {
        // The queue looks twice a second. Check the same operation across several passes.
        for _ in 0..3 {
            self.check();
            self.entry(queued, "queued").await;
            assert_no_launch(&self.core);
            tokio::time::sleep(Duration::from_millis(550)).await;
        }
        self.entry(queued, "queued").await;
        assert_no_launch(&self.core);
    }

    fn move_until_check(
        &self,
        target: &Account,
    ) -> (RemovalCheck, tokio::task::JoinHandle<()>, Launch) {
        let service = self.core.service();
        let check = RemovalCheck(service.pty.park_check_of(self.id()));
        let scope = GateScope::Terminal(self.id().into());
        let moving = tokio::task::spawn_blocking(move || {
            service.pty.test_enforce_gate_scope(&service, scope)
        });
        assert!(
            check.0.parks_within(BOUND),
            "the removal move did not reach verification"
        );
        let launch = last_launch(&self.core);
        assert_resume(&launch, target, &self.launch);
        assert_eq!(brief_count(&launch), 0);
        (check, moving, launch)
    }

    async fn delivered(&mut self, queued: &Value, target: &Account, first: u64) {
        let mut briefs = 0;
        let mut peers = Vec::new();
        // A move can resume in silence first. Its successor must verify before the queue
        // can use it. A stopped worker can instead start directly with the brief.
        for generation in first..=4 {
            let launch = last_launch(&self.core);
            assert_resume(&launch, target, &self.launch);
            let terminal = json!({"id":self.id(),"generation":generation});
            let peer = verified_claude(&self.core, &terminal, &launch, true).await;
            peers.push(peer);
            briefs += brief_count(&launch);
            if briefs > 0 {
                break;
            }
        }
        assert_eq!(briefs, 1);
        self.entry(queued, "admitted").await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        self.entry(queued, "admitted").await;
        assert_no_launch(&self.core);
    }
}

const REMOVAL_BRIEF: &str = "Count the rows after removal from the plan";

fn brief_count(launch: &Launch) -> usize {
    launch
        .args
        .iter()
        .map(|arg| arg.matches(REMOVAL_BRIEF).count())
        .sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_silent_resume_moves_the_queued_task_once() {
    let (mut scene, _) = Removal::moved(false).await;
    let other = scene.other(20).await;
    let queued = scene.dispatch(None).await;
    assert_eq!(queued["dispatcher"]["kind"], "owner", "{queued}");
    let (check, moving, launch) = scene.move_until_check(&other);
    let terminal = json!({"id":scene.id(),"generation":3});
    let _peer = verified_claude(&scene.core, &terminal, &launch, true).await;
    scene.entry(&queued, "queued").await;
    drop(check);
    moving.await.unwrap();
    scene.assert_stopped();
    scene.delivered(&queued, &other, 4).await;
    assert_eq!(move_states(&scene.core, &scene.terminal), ["done", "done"]);
    assert!(scene.notices(&queued).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_verified_agent_waiting_after_removal_gets_the_queued_brief_once() {
    let (mut scene, _) = Removal::moved(false).await;
    let other = scene.other(20).await;
    let queued = scene.dispatch(None).await;

    // Keep the move open until the successor has verified and is listening for mail.
    let (check, moving, launch) = scene.move_until_check(&other);
    let terminal = json!({"id":scene.id(),"generation":3});
    let _peer = verified_claude(&scene.core, &terminal, &launch, true).await;
    let mut listening = wait_for_dispatch_at(&scene.core, &scene.worker, &launch, 3).await;
    scene.entry(&queued, "queued").await;
    drop(check);
    moving.await.unwrap();

    let task = queued["task_id"].as_str().unwrap();
    read_dispatch_at(
        &scene.core,
        &scene.worker,
        &mut listening,
        task,
        REMOVAL_BRIEF,
        3,
    )
    .await;
    scene.assignment(&queued, "admitted").await;
    assert_eq!(move_states(&scene.core, &scene.terminal), ["done", "done"]);
    assert!(scene.notices(&queued).is_empty());
    assert!(terminal_generation(&scene.core, &terminal, 3).is_some());
    let letters: i64 = scene
        .core
        .db()
        .query_row(
            "SELECT count(*) FROM messages WHERE task_id = ?1 AND to_role_id = ?2
         AND json_extract(notice, '$.event') = 'dispatched'",
            params![task, scene.worker["role"]["id"].as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(letters, 1);
    assert_no_launch(&scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_move_that_never_verifies_leaves_one_brief_for_the_stopped_agent() {
    let core = looks_often("recovery_retry_ms = 100\nmove_confirm_ms = 5000\n");
    let (mut scene, _) = Removal::moved_in(core, false).await;
    let other = scene.other(20).await;
    let queued = scene.dispatch(None).await;
    // The gate waits for the silent successor to time out before the queue can start it.
    scene.stopped();
    let silent = last_launch(&scene.core);
    assert_resume(&silent, &other, &scene.launch);
    assert_eq!(brief_count(&silent), 0);
    let third = json!({"id":scene.id(),"generation":3});
    assert!(ended_at(&scene.core, &third).is_some());
    let state = adapter(&scene.core, &third).unwrap();
    assert!(state["confirmation"]["Ended"].is_object(), "{state}");
    assert_eq!(
        move_states(&scene.core, &scene.terminal),
        ["done", "failed"]
    );

    let launch = last_launch(&scene.core);
    assert_resume(&launch, &other, &scene.launch);
    assert_eq!(brief_count(&launch), 1);
    let fourth = json!({"id":scene.id(),"generation":4});
    let _peer = verified_claude(&scene.core, &fourth, &launch, true).await;
    scene.assignment(&queued, "admitted").await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    scene.assignment(&queued, "admitted").await;
    assert_no_launch(&scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_silent_resume_stops_once_and_keeps_the_leads_task_queued() {
    lead_dispatch_during_removal(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_silent_resume_keeps_the_leads_task_queued_when_moves_are_disabled() {
    lead_dispatch_during_removal(false).await;
}

async fn lead_dispatch_during_removal(moves: bool) {
    let (mut scene, lead) = Removal::moved(true).await;
    let (lead_id, mut lead) = lead.unwrap();
    if !moves {
        scene.pair.first.reading(&scene.core, 20, far_reset());
    }
    scene.remove(moves);
    let queued = scene.dispatch(Some(&mut lead)).await;
    assert_eq!(queued["dispatcher"]["role_id"], lead_id, "{queued}");
    scene.stopped();
    scene.held(&queued).await;
    let notices = scene.notices(&queued);
    assert_eq!(notices.len(), 1, "moves={moves}: {notices:?}");
    let (to, notice) = &notices[0];
    assert_eq!(to, lead_id.as_str().unwrap());
    assert_eq!(notice["queued_dispatch_id"], queued["op_id"], "{notice}");
    assert_eq!(notice["result"], "account_removed", "{notice}");
    assert!(notice["assignment_id"].is_null(), "{notice}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_silent_resume_stops_without_a_dispatch() {
    let (scene, _) = Removal::moved(false).await;
    scene.remove(true);
    scene.stopped();
    assert_no_launch(&scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dispatch_queued_during_removal_goes_out_once_when_the_plan_has_room() {
    let (mut scene, _) = Removal::moved(false).await;
    let other = scene.other(100).await;
    let queued = scene.dispatch(None).await;
    assert_eq!(queued["dispatcher"]["kind"], "owner", "{queued}");
    scene.stopped();
    scene.held(&queued).await;
    other.reading(&scene.core, 20, far_reset());
    scene.delivered(&queued, &other, 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_waits_for_a_draft_on_the_silent_resume() {
    let (scene, _) = Removal::moved(false).await;
    scene.core.service().pty.test_type(scene.id(), b"draft");
    scene.remove(true);
    scene.pending();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_waits_for_the_silent_resumes_open_mail_wait() {
    let (scene, _) = Removal::moved(false).await;
    let _wait = wait_for_dispatch(&scene.core, &scene.worker, &scene.launch).await;
    scene.remove(true);
    scene.pending();
    assert!(scene.core.service().mail.waits.takes_mail_now(
        scene.worker["role"]["id"].as_str().unwrap(),
        scene.id(),
        2
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_waits_for_the_resumed_agents_turn() {
    let (mut scene, _) = Removal::moved(false).await;
    let turn = json!({"hook_event_name":"UserPromptSubmit","session_id":scene.launch.session,
        "prompt":"Count the rows"});
    hook(&mut scene.peer, &scene.terminal, "UserPromptSubmit", turn).await;
    wait("the first turn", || {
        (adapter(&scene.core, &scene.terminal)?["binding"]["state"] == "running").then_some(())
    })
    .await;
    scene.remove(true);
    scene.pending();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_alone_waits_for_idle_after_the_silent_move() {
    let (scene, _) = Removal::moved(false).await;
    let changed = scene
        .core
        .db()
        .execute(
            "UPDATE accounts SET limit_ceiling_percent = 10 WHERE id = ?1",
            [&scene.pair.second.id],
        )
        .unwrap();
    assert_eq!(changed, 1);
    scene.pending();
    scene.assert_silent();
}

async fn assert_removed_hold_and_delivery(scene: &mut Removal, lead_id: &Value, queued: &Value) {
    let detail = scene
        .owner
        .req("task.get", json!({"task":{"task_id":queued["task_id"]}}))
        .await;
    let entry = &ok(&detail)["task"]["queued_dispatches"][0];
    assert_eq!(entry["state"], "queued", "{detail}");
    assert!(entry["reason"].is_null(), "{detail}");
    assert_eq!(entry["error"]["code"], "account_unusable", "{detail}");
    assert_eq!(
        entry["error"]["details"]["reason"], "outside_plan",
        "{detail}"
    );
    assert_eq!(
        entry["error"]["details"]["account_id"], scene.pair.second.id,
        "{detail}"
    );
    scene.held(queued).await;
    let notices = scene.notices(queued);
    assert_eq!(notices.len(), 1, "{notices:?}");
    let (to, notice) = &notices[0];
    assert_eq!(to, lead_id.as_str().unwrap());
    assert_eq!(notice["queued_dispatch_id"], queued["op_id"], "{notice}");
    assert_eq!(notice["result"], "account_removed", "{notice}");
    assert!(notice["assignment_id"].is_null(), "{notice}");
    let other = scene.other(20).await;
    scene.delivered(queued, &other, 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_silent_resume_at_a_limit_stops_for_removal_and_updates_the_queued_task() {
    let (mut scene, lead) = Removal::moved(true).await;
    let (lead_id, mut lead) = lead.unwrap();
    let changed = scene
        .core
        .db()
        .execute(
            "UPDATE accounts SET limit_ceiling_percent = 0 WHERE id = ?1",
            [&scene.pair.second.id],
        )
        .unwrap();
    assert_eq!(changed, 1);
    scene.remove(true);
    let queued = scene.dispatch(Some(&mut lead)).await;
    assert_eq!(queued["dispatcher"]["role_id"], lead_id, "{queued}");
    scene.stopped();
    let state = adapter(&scene.core, &scene.terminal).unwrap();
    assert!(state["failback_plan"].is_null(), "{state}");
    assert_removed_hold_and_delivery(&mut scene, &lead_id, &queued).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_confirmed_idle_at_a_limit_stops_for_removal_and_delivers_the_queued_task_once() {
    let (mut scene, lead) = Removal::moved(true).await;
    let (lead_id, mut lead) = lead.unwrap();
    let changed = scene
        .core
        .db()
        .execute(
            "UPDATE accounts SET limit_ceiling_percent = 0 WHERE id = ?1",
            [&scene.pair.second.id],
        )
        .unwrap();
    assert_eq!(changed, 1);
    scene.remove(true);
    let queued = scene.dispatch(Some(&mut lead)).await;
    assert_eq!(queued["dispatcher"]["role_id"], lead_id, "{queued}");
    idle(&scene.core, &mut scene.peer, &scene.terminal, &scene.launch).await;
    let live = adapter(&scene.core, &scene.terminal).unwrap();
    assert!(live["binding"]["idle_confirmed_at"].is_string(), "{live}");
    let db = store(&scene.core);
    assert!(
        scene
            .core
            .service()
            .pty
            .claude_account_idle(&db.lock().unwrap(), &scene.pair.second.id)
            .unwrap()
    );
    scene.check();
    assert!(
        ended_at(&scene.core, &scene.terminal).is_some(),
        "confirmed idle generation must stop: {}",
        adapter(&scene.core, &scene.terminal).unwrap()
    );
    let state = adapter(&scene.core, &scene.terminal).unwrap();
    assert_eq!(state["removed_from_plan"], true, "{state}");
    assert!(state["binding"]["gate_stop"].is_null(), "{state}");
    assert!(state["failback_plan"].is_null(), "{state}");
    assert_removed_hold_and_delivery(&mut scene, &lead_id, &queued).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_confirmed_idle_at_a_vendor_limit_records_removal_and_keeps_vendor_stop_time() {
    let (mut scene, lead) = Removal::moved(true).await;
    let (lead_id, mut lead) = lead.unwrap();
    let sample = now();
    scene.pair.second.reading(&scene.core, 100, far_reset());
    scene.remove(true);
    let queued = scene.dispatch(Some(&mut lead)).await;
    assert_eq!(queued["dispatcher"]["role_id"], lead_id, "{queued}");
    idle(&scene.core, &mut scene.peer, &scene.terminal, &scene.launch).await;
    let live = adapter(&scene.core, &scene.terminal).unwrap();
    assert!(live["binding"]["idle_confirmed_at"].is_string(), "{live}");
    let db = store(&scene.core);
    assert!(
        scene
            .core
            .service()
            .pty
            .claude_account_idle(&db.lock().unwrap(), &scene.pair.second.id)
            .unwrap()
    );
    scene.check();
    assert!(
        ended_at(&scene.core, &scene.terminal).is_some(),
        "confirmed idle generation at vendor limit must stop: {}",
        adapter(&scene.core, &scene.terminal).unwrap()
    );
    let state = adapter(&scene.core, &scene.terminal).unwrap();
    assert_eq!(state["removed_from_plan"], true, "{state}");
    assert!(state["binding"]["gate_stop"].is_null(), "{state}");
    assert!(state["failback_plan"].is_null(), "{state}");
    let stop = store(&scene.core)
        .lock()
        .unwrap()
        .claude_vendor_stop_since(&scene.pair.second.id, sample)
        .unwrap();
    assert!(
        stop.is_some_and(|at| at >= sample),
        "claude_vendor_stop_since must keep the vendor stop time: {stop:?}, {state}"
    );
    assert_eq!(
        stop,
        state["vendor_gate_stopped_at"].as_i64(),
        "stop time must come from vendor_gate_stopped_at: {state}"
    );
    assert_removed_hold_and_delivery(&mut scene, &lead_id, &queued).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_waits_for_idle_after_a_persons_bare_resume() {
    let core = looks_often("");
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (worker, first) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.second.id,
            "worker",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &worker["terminal"], &first, false).await;
    idle(&core, &mut peer, &worker["terminal"], &first).await;
    let response = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":worker["role"]["id"],"expect_generation":1,"grace_ms":0,
                "session":"resume","account_id":pair.second.id,"expect_account_id":pair.second.id
            }),
            Uuid::now_v7(),
        )
        .await;
    let terminal = ok(&response)["terminal"].clone();
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.second, &first);
    let peer = verified_claude(&core, &terminal, &launch, true).await;
    let scene = Removal {
        core,
        owner,
        pair,
        worker,
        terminal,
        launch,
        peer,
    };
    scene.assert_silent();
    assert!(move_states(&scene.core, &scene.terminal).is_empty());
    scene.remove(true);
    scene.check();
    assert!(crate::pty::tests_hook::gate_pending(
        &service.pty,
        scene.id(),
        2
    ));
    assert!(terminal_generation(&scene.core, &scene.terminal, 2).is_some());
    assert_no_launch(&scene.core);
    drop(service);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_rechecks_input_before_reserving_the_stop() {
    let (scene, _) = Removal::moved(false).await;
    scene.remove(true);
    let gate = crate::pty::tests_hook::park_at("before gate input fence", scene.id());
    let service = scene.core.service();
    let scope = GateScope::Terminal(scene.id().into());
    let check =
        tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope));
    let parked = gate.parks_within(BOUND);
    if parked {
        scene
            .core
            .service()
            .pty
            .test_type(scene.id(), b"keep this\r");
    }
    gate.open();
    check.await.unwrap();
    assert!(parked, "the gate never reached the input fence");
    let typed = scene
        .core
        .service()
        .pty
        .typed(scene.id(), 2)
        .expect("the worker survived");
    assert!(typed.entered.is_some(), "the key was lost");
    assert!(crate::pty::tests_hook::gate_pending(
        &scene.core.service().pty,
        scene.id(),
        2
    ));
    assert!(terminal_generation(&scene.core, &scene.terminal, 2).is_some());
    assert_no_launch(&scene.core);
}
