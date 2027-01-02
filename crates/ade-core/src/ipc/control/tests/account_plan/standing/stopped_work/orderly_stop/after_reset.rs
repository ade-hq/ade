//! What whoever gave out the work hears after the reset of an agent that did not go on: once, also
//! over restarts of adehq, and that the limit has reset only when a reading proves it
//! (docs/contracts/tasks.md 2.4).
use super::super::super::resumed::{is_proved, resumed, stopped, used_up};
use super::*;

mod by_person;
mod in_settings;

const STOPPED: &str = "The person stopped it.";
const STOPPED_AT_LIMIT: &str = "The person stopped it. Its usage limit was used up.";
const DUE: &str = "Its limit was due to reset, but it did not go on.";
const DUE_DOWN: &str =
    "Its limit was due to reset, but it did not go on: its process is not running.";
const RESET_DOWN: &str = "Its limit has reset, but it did not go on: its process is not running.";

/// A worker with a task that is told as standing at its limit until in an hour.
async fn at_its_limit(team: &mut Team, key: &str) -> (Role, Work, Value) {
    let (started, launch, work) = team.given(key).await;
    let mut role = Role::reaches_its_limit(&team.core, &started, launch).await;
    used_up(&team.core, &mut role, now() + 60 * MINUTE).await;
    wait("the limit on the work", || {
        (work.told(&team.core).len() == 1).then_some(())
    })
    .await;
    let record = work.ended(&team.core);
    assert_eq!(record["reason"], "at_limit", "{record}");
    assert_eq!(record["goes_on"], Value::Null, "nobody promises it");
    assert_eq!(record["wait_over"], Value::Null, "{record}");
    let what = "Its usage limit is used up.";
    assert!(work.told(&team.core)[0].1.contains(what));
    (role, work, record)
}

async fn team() -> Team {
    let team = Team::of("recovery_tick_ms = 50\n").await;
    team.core.service().pty.test_queue_turn_gates();
    let accounts = [(&team.pair.first, None), (&team.pair.second, None)];
    plan(&team.core, &team.pair.project, &accounts, &[], false);
    team
}

/// Moves the assignment's start instead of waiting for the 10 minutes after it.
fn given_an_hour_ago(core: &Core, work: &Work) {
    let moved = "UPDATE assignment_generations SET started_at = ?2
         WHERE assignment_id IN (SELECT id FROM task_assignments WHERE task_id = ?1)";
    let started = params![work.task, now() - 60 * MINUTE];
    under_lock(core, || {
        assert!(core.db().execute(moved, started).unwrap() > 0);
    });
}

/// Waits for this record, apart from its time, with this many notices, and that it stays so. Gives
/// the time, which the windows show beside the words.
async fn says(team: &Team, work: &Work, record: &Value, told: usize, what: &str) -> Value {
    let shown = || {
        let mut shown = work.ended(&team.core);
        shown.as_object_mut()?.remove("at");
        (shown == *record && work.told(&team.core).len() == told).then_some(())
    };
    wait(&format!("{record}"), shown).await;
    two_looks(&team.core).await;
    shown().expect("the record and the notices stay");
    assert_eq!(work.rows(&team.core).len(), told, "one row for a notice");
    let notices = work.told(&team.core);
    let last = &notices.last().unwrap().1;
    assert!(last.contains(what), "{last}");
    work.ended(&team.core)["at"].clone()
}

async fn has_room_again(team: &Team) {
    let proved = traced(&team.core, PROVED);
    five_hour(
        &team.core,
        &team.pair.first,
        (2, now() + 300 * MINUTE),
        now(),
    );
    wait("the proof", || {
        (traced(&team.core, PROVED) > proved).then_some(())
    })
    .await;
    team.core.service().pty.age_reset_proofs(MINUTE);
}

/// The record of a person's stop and its notice, with the time at which this generation ended.
fn stopped_by_person(core: &Core, role: &Role, work: &Work, at_limit: bool) -> (Value, String) {
    let at = ended_at(core, &role.terminal).expect("the agent has ended");
    let mut record =
        json!({"reason": "stopped_by_person", "evidence": "process_exit", "at": timestamp(at)});
    if at_limit {
        record["at_limit"] = json!(true);
    }
    let what = if at_limit { STOPPED_AT_LIMIT } else { STOPPED };
    (record, work.notice("worker", what, at, None, at))
}

/// The limit was told first and the person's stop after it, and nothing else.
#[track_caller]
fn told_after_the_limit(core: &Core, work: &Work, limit: &Value, stop: &(Value, String)) {
    let (record, notice) = stop;
    assert_eq!(work.ended(core), *record);
    assert_eq!(work.rows(core), [limit.clone(), record.clone()]);
    let told = work.told(core);
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[1].0["result"], "stopped_by_person");
    assert_eq!(told[1].1, *notice);
}

/// With the menu of the client open, after a cancelled wait and with its setting off Claude Code
/// reports nothing, and Escape is one report that changes nothing. So the time decides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_did_not_go_on_is_told_once_and_a_later_proof_changes_only_the_words() {
    for escape in [false, true] {
        let mut team = team().await;
        let (mut role, work, _) = at_its_limit(&mut team, "worker").await;
        if escape {
            role.reports("Interrupt", json!({})).await;
        }
        let reset = now() - 11 * MINUTE;
        two_hours_ago(&team.core, &team.pair, &[&role], reset);
        given_an_hour_ago(&team.core, &work);
        let due = json!({"reason": "at_limit", "evidence": "adapter_state",
            "until": timestamp(reset), "wait_over": true});
        says(&team, &work, &due, 2, DUE).await;
        assert_eq!(role.state(&team.core), "at_limit");

        has_room_again(&team).await;
        let shown = waits_for(&mut team.owner, &team.pair, &role, "limit_reset").await;
        let proved = json!({"reason": "limit_reset", "evidence": "adapter_state",
            "wait": shown["id"]});
        says(&team, &work, &proved, 2, DUE).await;

        role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
            .await;
        wait("the line to go", || {
            work.ended(&team.core).is_null().then_some(())
        })
        .await;
        assert_eq!(work.told(&team.core).len(), 2);
    }
}

/// Ten minutes after the start of the resumed agent and not at once: it may still go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_of_adehq_tells_nobody_again_of_an_agent_that_stands_at_the_same_limit() {
    let mut team = team().await;
    let (role, work, record) = at_its_limit(&mut team, "worker").await;
    // The worker has read the assignment, so its restart has no unread task to act on.
    let (mut worker, _) = team.core.capability(&role.launch).await;
    let inbox = worker
        .req("mail.inbox", json!({"task_id": work.task}))
        .await;
    let ack = worker
        .req(
            "mail.ack",
            json!({"message_ids": [ok(&inbox)["messages"][0]["id"]]}),
        )
        .await;
    ok(&ack);
    team.restarts().await;
    let mut role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
    two_looks(&team.core).await;
    assert_eq!(work.told(&team.core).len(), 1, "one limit is told once");
    assert_eq!(work.ended(&team.core), record);

    let (since, reset) = (now() - 120 * MINUTE, now() - 11 * MINUTE);
    under_lock(&team.core, || {
        let moved = "UPDATE generations SET launch = json_set(launch,
                '$.adapter.binding.state_since', ?2, '$.adapter.binding.limit.resets_at', ?3,
                '$.adapter.carried_limit.since', ?4, '$.adapter.carried_limit.resets_at', ?5)
             WHERE terminal_id = ?1 AND n = 2";
        let terminal = role.terminal["id"].as_str();
        let times = params![terminal, timestamp(since), timestamp(reset), since, reset];
        assert_eq!(team.core.db().execute(moved, times).unwrap(), 1);
        // The first generation too: a later start looks for the limit there.
        let ended = "UPDATE generations SET launch = json_set(launch, '$.adapter.turn.end.at', ?2)
             WHERE terminal_id = ?1 AND n = 1";
        let ended = team.core.db().execute(ended, params![terminal, since]);
        assert_eq!(ended.unwrap(), 1);
        let read_at = now() - 110 * MINUTE;
        team.pair.first.reading_at(&team.core, 100, reset, read_at);
    });
    two_looks(&team.core).await;
    assert_eq!(work.told(&team.core).len(), 1, "the agent has just started");
    given_an_hour_ago(&team.core, &work);
    let due = json!({"reason": "at_limit", "evidence": "adapter_state",
        "until": timestamp(reset), "wait_over": true});
    let at = says(&team, &work, &due, 2, DUE).await;
    assert_eq!(at, record["at"], "it has stood since then");

    // The same stop keeps its time through all that follows.
    team.restarts().await;
    assert_eq!(says(&team, &work, &due, 2, DUE).await, at);
    let proved = traced(&team.core, PROVED);
    role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
    assert_eq!(says(&team, &work, &due, 2, DUE).await, at);
    assert_eq!(role.state(&team.core), "at_limit");
    // The start needed a fresh reading, and that proves the reset. The lead has been told.
    is_proved(&team.core, proved).await;
    let shown = waits_for(&mut team.owner, &team.pair, &role, "limit_reset").await;
    let known = json!({"reason": "limit_reset", "evidence": "adapter_state", "wait": shown["id"]});
    assert_eq!(says(&team, &work, &known, 2, DUE).await, at);
}

/// Nobody has started the agent again. A person's own stop was told as it came, so the lead hears
/// nothing more of that agent after the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_is_down_after_its_reset_is_told_as_one_that_does_not_run() {
    for (proved, by_person) in [(false, false), (true, false), (false, true)] {
        let mut team = team().await;
        let (role, work, limit) = at_its_limit(&mut team, "worker").await;
        if by_person {
            let stops = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0});
            let answer = team
                .owner
                .mutation("agent.stop", stops, Uuid::now_v7())
                .await;
            ok(&answer);
            let stop = stopped_by_person(&team.core, &role, &work, true);
            told_after_the_limit(&team.core, &work, &limit, &stop);
            for _ in 0..2 {
                let room = (2, now() + 300 * MINUTE);
                five_hour(&team.core, &team.pair.first, room, now());
                team.restarts().await;
                two_looks(&team.core).await;
                told_after_the_limit(&team.core, &work, &limit, &stop);
            }
            assert_no_launch(&team.core);
            continue;
        }
        // Without a proof the ten minutes have passed, and with one they have not.
        let reset = now() - if proved { 5 } else { 11 } * MINUTE;
        team.restarts_after(|saved| {
            let moved = "UPDATE task_assignments
                 SET worker_ended = json_set(worker_ended, '$.until', ?2) WHERE task_id = ?1 AND purpose = 'work'";
            let moved = saved.execute(moved, params![work.task, timestamp(reset)]);
            assert_eq!(moved.unwrap(), 1);
        })
        .await;
        let due = json!({"reason": "at_limit", "evidence": "process_exit",
            "until": timestamp(reset), "wait_over": true});
        let known = json!({"reason": "limit_reset", "evidence": "process_exit"});
        if proved {
            two_looks(&team.core).await;
            assert_eq!(work.told(&team.core).len(), 1, "it is not known yet");
            let room = (2, now() + 300 * MINUTE);
            five_hour(&team.core, &team.pair.first, room, now());
        }
        let (record, what) = if proved {
            (&known, RESET_DOWN)
        } else {
            (&due, DUE_DOWN)
        };
        let at = says(&team, &work, record, 2, what).await;
        assert_no_launch(&team.core);
        if !proved {
            assert_eq!(at, limit["at"], "it has stood since then");
            team.restarts().await;
            says(&team, &work, record, 2, what).await;
        }
    }
}

/// Event: a person stops the agent at its limit and adehq runs on past the reset. The stop is told as
/// it comes, and the reset of an agent that the person keeps down is no news.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_a_person_stopped_is_told_at_the_stop_and_not_after_its_reset() {
    let mut team = team().await;
    let (role, work, limit) = at_its_limit(&mut team, "worker").await;
    two_looks(&team.core).await;
    stopped(&mut team.owner, &role).await;
    let stop = stopped_by_person(&team.core, &role, &work, true);
    told_after_the_limit(&team.core, &work, &limit, &stop);

    // The reset was due longer ago than the ten minutes, and then a reading proves it.
    let (reset, read_at) = (now() - 11 * MINUTE, now() - 110 * MINUTE);
    five_hour(&team.core, &team.pair.first, (100, reset), read_at);
    two_looks(&team.core).await;
    told_after_the_limit(&team.core, &work, &limit, &stop);
    let room = (2, now() + 300 * MINUTE);
    five_hour(&team.core, &team.pair.first, room, now());
    two_looks(&team.core).await;
    told_after_the_limit(&team.core, &work, &limit, &stop);
    assert_no_launch(&team.core);
}

/// No time comes at which it would be told, so the start of adehq says that it is not running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_is_down_at_a_limit_without_a_date_is_told_as_ended() {
    let mut team = team().await;
    let (role, work, _) = at_its_limit(&mut team, "worker").await;
    team.restarts_after(|saved| {
        let undated = "UPDATE task_assignments
             SET worker_ended = json_remove(worker_ended, '$.until') WHERE task_id = ?1 AND purpose = 'work'";
        assert_eq!(saved.execute(undated, [&work.task]).unwrap(), 1);
    })
    .await;
    for _ in 0..2 {
        let (record, notice) = ended(&team.core, &role.terminal, &work, "worker");
        assert_eq!(work.ended(&team.core), record);
        let told = work.told(&team.core);
        assert_eq!(told.len(), 2, "{told:?}");
        assert_eq!(told[1].1, notice);
        team.restarts().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_before_reset_keeps_the_task_unread_and_the_agent_at_limit() {
    resume_at_limit(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_at_a_carried_limit_reports_an_enabled_automatic_restart() {
    resume_at_limit(true).await;
}

async fn resume_at_limit(by_itself: bool) {
    let mut team = team().await;
    let (role, _, limit) = at_its_limit(&mut team, "worker").await;
    if by_itself {
        allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    }
    team.restarts().await;
    let held = by_itself.then(|| {
        let service = team.core.service();
        let (ready, holding) = std::sync::mpsc::channel();
        let (release, pressed) = std::sync::mpsc::channel::<()>();
        let worker = thread::spawn(move || {
            let mut turn = None;
            wait_blocking("the recovery writer", || {
                turn = service.recovery.try_writer();
                turn.is_some()
            });
            ready.send(()).unwrap();
            let _ = pressed.recv_timeout(BOUND);
        });
        holding.recv_timeout(BOUND).unwrap();
        (release, worker)
    });
    // This is an answer to a question asked after the stop.
    five_hour(&team.core, &team.pair.first, (2, far_reset()), now());
    let answer = team
        .owner
        .mutation(
            "agent.relaunch",
            json!({"role_id":role.id,"expect_generation":1,"session":"resume","grace_ms":0}),
            Uuid::now_v7(),
        )
        .await;
    if let Some((release, worker)) = held {
        drop(release);
        worker.join().unwrap();
    }
    let result = ok(&answer);
    let launch = last_launch(&team.core);
    assert_eq!(launch.session, role.launch.session);
    assert!(
        launch.args.iter().all(|arg| arg != "--"),
        "a resume at a carried limit must have no read-mail prompt: {:?}",
        launch.args
    );
    assert_eq!(
        result["unread_dispatch_after_reset"],
        json!({"by_itself":by_itself,"at":limit["until"]})
    );
    let terminal = &result["terminal"];
    let _peer = verified_claude(&team.core, terminal, &launch, true).await;
    let state = adapter(&team.core, terminal).expect("the resumed adapter");
    assert_eq!(state["prompt_passed"], false);
    assert_eq!(state["binding"]["state"], "at_limit");
    let shared = team.core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    assert!(
        store
            .has_unread_dispatch(role.id.as_str().unwrap())
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_on_by_person_after_reset_starts_once_and_tells_the_agent_to_read_its_task() {
    if !require_probe() {
        return;
    }
    for automatic in [false, true] {
        let mut team = team().await;
        let mut role = Role::limited(&team.core, &mut team.owner, &team.pair, "worker").await;
        used_up(&team.core, &mut role, far_reset()).await;
        stopped(&mut team.owner, &role).await;
        let role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
        if automatic {
            allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
        }
        let worker = json!({"role":{"id":role.id}});
        let work = team.lead.gives(&worker).await;

        let (since, reset) = (now() - 120 * MINUTE, now() - 11 * MINUTE);
        under_lock(&team.core, || {
            let db = team.core.db();
            let terminal = role.terminal["id"].as_str();
            let moved = "UPDATE generations SET launch = json_set(launch,
                    '$.adapter.binding.state_since', ?2, '$.adapter.binding.limit.resets_at', ?3,
                    '$.adapter.carried_limit.since', ?4, '$.adapter.carried_limit.resets_at', ?5)
                 WHERE terminal_id = ?1 AND n = 2";
            let times = params![terminal, timestamp(since), timestamp(reset), since, reset];
            assert_eq!(db.execute(moved, times).unwrap(), 1);
            let marked = "UPDATE recovery_marks SET resets_at = ?2
                          WHERE terminal_id = ?1 AND generation = 1 AND at_limit = 1";
            assert_eq!(db.execute(marked, params![terminal, reset]).unwrap(), 1);
            team.pair
                .first
                .reading_at(&team.core, 100, reset, now() - 110 * MINUTE);
        });
        two_looks(&team.core).await;
        let proved = traced(&team.core, PROVED);
        five_hour(&team.core, &team.pair.first, (2, far_reset()), now());
        is_proved(&team.core, proved).await;
        waits_for(&mut team.owner, &team.pair, &role, "limit_reset").await;

        let answer = team
            .owner
            .mutation(
                "agent.relaunch",
                json!({"role_id":role.id,"expect_generation":2,"session":"resume"}),
                Uuid::now_v7(),
            )
            .await;
        let result = ok(&answer);
        assert_eq!(result["terminal"]["generation"], 3);
        assert!(
            !result
                .as_object()
                .unwrap()
                .contains_key("unread_dispatch_after_reset")
        );
        assert_one_dispatch_turn(&mut team, role, work, false).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_on_by_core_after_reset_starts_once_and_tells_the_agent_to_read_its_task() {
    if !require_probe() {
        return;
    }
    let mut team = team().await;
    let (role, work, _) = at_its_limit(&mut team, "worker").await;
    allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    // Move the end of the actual failed turn and its status line with the
    // account clock. Otherwise the later room reading predates the stop.
    let reset = now() - 30 * MINUTE;
    under_lock(&team.core, || {
        let moved = "UPDATE generations SET launch = json_set(launch,
            '$.adapter.turn.end.at', ?2, '$.adapter.binding.limit.resets_at', ?3)
            WHERE terminal_id=?1 AND n=1";
        assert_eq!(
            team.core
                .db()
                .execute(
                    moved,
                    params![
                        role.terminal["id"].as_str(),
                        now() - 120 * MINUTE,
                        timestamp(reset)
                    ]
                )
                .unwrap(),
            1
        );
    });
    has_room_after(&team.core, &team.pair, &role, reset).await;
    wait("the restart by adehq", || {
        (traced(&team.core, "recovery.standing_restart") > 0).then_some(())
    })
    .await;
    assert_one_dispatch_turn(&mut team, role, work, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_dialogue_cannot_wake_on_dispatch_mail_at_its_limit() {
    let mut team = team().await;
    let Some(dialogue) = Dialogue::install(&team.core).await else {
        return;
    };
    let mut role = dialogue
        .limited(&team.core, &mut team.owner, &team.pair)
        .await;
    let reset = far_reset() / 1000 * 1000;
    used_up(&team.core, &mut role, reset).await;
    let worker = json!({"role":{"id":role.id}});
    let work = team.lead.gives(&worker).await;
    five_hour(&team.core, &team.pair.first, (2, reset), now());
    let resumed = team
        .owner
        .mutation(
            "agent.relaunch",
            json!({"role_id":role.id,"expect_generation":1,"session":"resume","grace_ms":0}),
            Uuid::now_v7(),
        )
        .await;
    let result = ok(&resumed);
    let launch = dialogue.launch();
    assert_eq!(launch.session, role.launch.session);
    let _peer = verified_claude(&team.core, &result["terminal"], &launch, true).await;
    assert_eq!(
        result["unread_dispatch_after_reset"],
        json!({"by_itself":false,"at":timestamp(reset)})
    );
    // Several passes of the managed transport have an idle session and the unread letter.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        dialogue.told(),
        0,
        "a letter must not start a turn at the carried limit"
    );
    assert_eq!(
        adapter(&team.core, &result["terminal"]).unwrap()["binding"]["state"],
        "at_limit"
    );
    read_dispatch_once(&team.core, &launch, work).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_after_reset_gets_one_line_to_continue_and_read_the_task() {
    let mut team = team().await;
    let Some(dialogue) = Dialogue::install(&team.core).await else {
        return;
    };
    let mut role = dialogue
        .limited(&team.core, &mut team.owner, &team.pair)
        .await;
    let worker = json!({"role":{"id":role.id}});
    let work = team.lead.gives(&worker).await;
    allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    has_room_after(&team.core, &team.pair, &role, now() - 30 * MINUTE).await;
    wait("one line after the reset", || {
        (dialogue.told() > 0).then_some(())
    })
    .await;
    let told = dialogue.told.lock().unwrap()[0].clone();
    let text = told["message"]["content"].as_str().unwrap();
    assert!(
        text.starts_with("adehq: ") && text.contains("ade mail inbox"),
        "the reset continuation must also tell the agent to read the task: {text}"
    );
    role.reports("UserPromptSubmit", json!({"prompt":text}))
        .await;
    read_dispatch_once(&team.core, &role.launch, work).await;
    role.reports("Stop", json!({"background_tasks":[]})).await;
    two_looks(&team.core).await;
    assert_eq!(dialogue.told(), 1);
    assert!(dialogue.launches.lock().unwrap().try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unattended_recovery_at_reset_starts_once_and_tells_the_agent_to_read_its_task() {
    let mut team = team().await;
    let (role, work, ended) = at_its_limit(&mut team, "worker").await;
    allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    let reset =
        crate::wire::accounts::parse_limit_timestamp(ended["until"].as_str().unwrap()).unwrap();
    team.restarts().await;
    wait("the ended worker's reset episode", || {
        let episodes: i64 = team.core.db().query_row(
            "SELECT count(*) FROM recovery_episodes WHERE cause = 'reset' AND wait_due_at = ?1 AND closed_at IS NULL",
            [reset], |row| row.get(0),
        ).unwrap();
        (episodes == 1).then_some(())
    }).await;
    reset_comes(&team.core, reset);
    five_hour(&team.core, &team.pair.first, (2, far_reset()), now());
    assert_one_dispatch_turn(&mut team, role, work, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unattended_dialogue_recovery_reads_the_task_in_its_only_turn() {
    use crate::agents::managed::{Queue, queue_path};
    use crate::wire::agents::ManagedTurnState;

    let mut team = team().await;
    let Some(dialogue) = Dialogue::install(&team.core).await else {
        return;
    };
    let mut role = dialogue
        .limited(&team.core, &mut team.owner, &team.pair)
        .await;
    let reset = far_reset() / 1000 * 1000;
    used_up(&team.core, &mut role, reset).await;
    let work = team.lead.gives(&json!({"role":{"id":role.id}})).await;
    allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    let (finish, ends) = mpsc::channel();
    *dialogue.finish.lock().unwrap() = Some(ends);

    team.restarts().await;
    wait("the ended dialogue's reset episode", || {
        let episodes: i64 = team.core.db().query_row(
            "SELECT count(*) FROM recovery_episodes WHERE role_id = ?1 AND cause = 'reset' AND wait_due_at = ?2 AND closed_at IS NULL",
            params![role.id.as_str(), reset], |row| row.get(0),
        ).unwrap();
        (episodes == 1).then_some(())
    }).await;
    reset_comes(&team.core, reset);
    five_hour(&team.core, &team.pair.first, (2, far_reset()), now());
    let launch = dialogue.launch();
    assert_eq!(launch.session, role.launch.session);
    let terminal = json!({"id":role.terminal["id"], "generation":2});
    let _peer = verified_claude(&team.core, &terminal, &launch, true).await;
    let first = wait("the recovery turn", || {
        dialogue.told.lock().unwrap().first().cloned()
    })
    .await;
    let text = first["message"]["content"].as_str().unwrap();
    assert!(
        text.contains("go on with the task you had begun") && text.contains("ade mail inbox"),
        "the recovered dialogue must continue and read the dispatch in one turn: {text}"
    );
    read_dispatch_once(&team.core, &launch, work).await;
    finish.send(()).unwrap();

    let turn = first["uuid"].as_str().unwrap().parse().unwrap();
    let queue = queue_path(
        team.core.service().platform.paths.as_ref(),
        terminal["id"].as_str().unwrap(),
        launch.session.parse().unwrap(),
    );
    wait("the recovered turn to end", || {
        let view = Queue::load(&queue).ok()?.view(Some(turn), true);
        (view.submission?.state == ManagedTurnState::Complete).then_some(())
    })
    .await;
    wait("the recovery line to be recorded as delivered", || {
        reasons(&team.core, &role)
            .iter()
            .any(|reason| reason == "delivered")
            .then_some(())
    })
    .await;
    two_looks(&team.core).await;
    assert_eq!(dialogue.told(), 1);
    assert!(dialogue.launches.lock().unwrap().try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_after_the_announced_reset_reads_the_task_without_a_limit_reading() {
    let mut team = team().await;
    let (role, work, _) = at_its_limit(&mut team, "worker").await;
    stopped(&mut team.owner, &role).await;
    fs::write(team.pair.first.home.join("remote-settings.json"), "{}").unwrap();
    under_lock(&team.core, || {
        let db = team.core.db();
        let marked = "UPDATE recovery_marks SET resets_at = ?2
                      WHERE terminal_id = ?1 AND generation = 1 AND at_limit = 1";
        let terminal = role.terminal["id"].as_str();
        assert_eq!(
            db.execute(marked, params![terminal, now() - MINUTE])
                .unwrap(),
            1
        );
        db.execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&team.pair.first.id],
        )
        .unwrap();
    });
    let result = team
        .owner
        .mutation(
            "agent.relaunch",
            json!({"role_id":role.id,"expect_generation":1,"session":"resume"}),
            Uuid::now_v7(),
        )
        .await;
    let result = ok(&result);
    assert_eq!(result["terminal"]["generation"], 2);
    assert_one_dispatch_turn(&mut team, role, work, false).await;
    assert!(result.get("unread_dispatch_after_reset").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_on_another_account_reads_the_task_without_a_limit() {
    let mut team = team().await;
    let (started, launch, work) = team.given("worker").await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&team.core, &terminal, &launch, false).await;
    let source = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    assert_ne!(source.state(&team.core), "at_limit");
    stopped(&mut team.owner, &source).await;

    let mut owner = team.core.owner().await;
    let input = json!({"role_id":source.id,"expect_generation":1,"session":"resume",
        "account_id":team.pair.second.id});
    let answer = tokio::spawn(async move {
        owner
            .mutation("agent.relaunch", input, Uuid::now_v7())
            .await
    });
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &source.launch);
    first_dispatch_prompt(&launch);
    let terminal = json!({"id":source.terminal["id"], "generation":2});
    let _peer = verified_claude(&team.core, &terminal, &launch, true).await;
    let result = answer.await.unwrap();
    assert_eq!(ok(&result)["terminal"]["generation"], 2);
    assert_eq!(
        adapter(&team.core, &terminal).unwrap()["binding"]["state"],
        "running"
    );
    read_dispatch_once(&team.core, &launch, work).await;
    two_looks(&team.core).await;
    assert_no_launch(&team.core);
}

fn first_dispatch_prompt(launch: &Launch) -> &str {
    let messages = launch.args.split(|arg| arg == "--").nth(1).unwrap_or(&[]);
    assert_eq!(
        messages.len(),
        1,
        "resume with an unread task must start with exactly one prompt: {:?}",
        launch.args
    );
    let line = &messages[0];
    assert!(
        line.contains("ade mail inbox"),
        "the first prompt must say how to read the task: {line}"
    );
    line
}

async fn assert_one_dispatch_turn(team: &mut Team, role: Role, work: Work, by_core: bool) {
    let launch = last_launch(&team.core);
    assert_eq!(launch.session, role.launch.session);
    let line = first_dispatch_prompt(&launch);
    assert!(
        line.starts_with("adehq: "),
        "go on after the reset must continue the work and tell the agent to read the task: {line}"
    );

    let next = role.terminal["generation"].as_u64().unwrap() + 1;
    let terminal = json!({"id": role.terminal["id"], "generation": next});
    let peer = verified_claude(&team.core, &terminal, &launch, true).await;
    assert_eq!(
        adapter(&team.core, &terminal).unwrap()["binding"]["state"],
        "running"
    );
    let path = transcript(&launch);
    let said = json!({"type": "user", "timestamp": timestamp(now()), "uuid": Uuid::now_v7(),
        "sessionId":launch.session, "message":{"role":"user","content":line}});
    let before = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{before}{said}\n")).unwrap();
    if by_core {
        wait("the first prompt was delivered", || {
            (reasons(&team.core, &role) == ["sent", "delivered"]).then_some(())
        })
        .await;
    }

    read_dispatch_once(&team.core, &launch, work).await;
    let role = Role {
        terminal,
        launch,
        peer,
        ..role
    };
    two_looks(&team.core).await;
    assert_ne!(
        waits(&mut team.owner, &team.pair, &role).await["reason"],
        "limit_reset"
    );
    assert_no_launch(&team.core);
}

async fn read_dispatch_once(core: &Core, launch: &Launch, work: Work) {
    let (mut receiver, _) = core.capability(launch).await;
    let query = json!({"task_id":work.task});
    let inbox = receiver.req("mail.inbox", query.clone()).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{inbox}");
    let ack = receiver
        .req("mail.ack", json!({"message_ids":[messages[0]["id"]]}))
        .await;
    ok(&ack);
    let inbox = receiver.req("mail.inbox", query).await;
    assert_eq!(ok(&inbox)["messages"], json!([]), "{inbox}");
}

/// Event: the account shows room before the reset that the stop names, or where it names none
/// (ADE-987). Until the wait begins, the time of that answer must not be told as the reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_before_the_named_reset_is_never_told_as_the_reset() {
    for named in [true, false] {
        let mut team = team().await;
        let (role, work) = if named {
            let (role, work, _) = at_its_limit(&mut team, "worker").await;
            (role, work)
        } else {
            // A usage limit that never named a reset: its record never had one to keep.
            let (started, launch, work) = team.given("worker").await;
            let role = Role::reaches_its_limit(&team.core, &started, launch).await;
            under_lock(&team.core, || {
                let undated = "UPDATE generations SET launch =
                        json_set(launch, '$.adapter.binding.limit.kind', 'usage_limit')
                     WHERE terminal_id = ?1 AND n = 1";
                let terminal = role.terminal["id"].as_str();
                let changed = team.core.db().execute(undated, params![terminal]);
                assert_eq!(changed.unwrap(), 1);
            });
            wait("the limit on the work", || {
                (work.told(&team.core).len() == 1).then_some(())
            })
            .await;
            (role, work)
        };
        let terminal = role.terminal["id"].as_str().unwrap();
        let record = work.ended(&team.core);
        assert_eq!(record["reason"], "at_limit", "named: {named}: {record}");
        assert_eq!(record["until"].is_null(), !named, "{record}");
        let proved = traced(&team.core, PROVED);
        let room = (2, now() + 300 * MINUTE);
        five_hour(&team.core, &team.pair.first, room, now());
        wait("room", || {
            (traced(&team.core, PROVED) > proved).then_some(())
        })
        .await;
        let service = team.core.service();
        service
            .pty
            .test_observe_task_turn(&service, terminal, now());
        assert_eq!(work.ended(&team.core), record, "named: {named}");
        assert_eq!(work.told(&team.core).len(), 1, "one limit is told once");

        service.pty.age_reset_proofs(MINUTE);
        let shown = waits_for(&mut team.owner, &team.pair, &role, "limit_reset").await;
        assert_eq!(shown["by_room"], true, "{shown}");
        wait("the record of the wait", || {
            (work.ended(&team.core)["reason"] == "limit_reset").then_some(())
        })
        .await;
        assert_eq!(work.ended(&team.core)["until"], Value::Null);
    }
}
