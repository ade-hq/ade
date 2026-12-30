//! What the turns of the one who should read do to an event it has not read (tasks.md 3.6). The
//! steps themselves are in the cases of `tasks/tests/mail/raised.rs`.

use super::*;
use crate::wire::agents::AdapterState;

const STEP: i64 = 15 * MINUTE;
const HOLD: i64 = 60 * MINUTE;
const UNREAD: &str = "notifications.owner_unread";

fn tick(core: &Core, at: i64) {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    crate::tasks::mail::tick(&service, &mut shared.lock().unwrap(), at);
}

/// The steps the journal has for a message, oldest first.
fn steps(core: &Core, id: &str) -> Vec<(String, i64)> {
    core.db()
        .prepare(
            "SELECT json_extract(data, '$.raised_to'), at FROM task_events
             WHERE kind = 'raised' AND json_extract(data, '$.message_id') = ?1 ORDER BY n",
        )
        .unwrap()
        .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn pm(at: i64) -> (String, i64) {
    ("pm".into(), at)
}

fn person(at: i64) -> (String, i64) {
    ("owner".into(), at)
}

/// How many notices the PM got about roles that do not read.
fn told_pm(core: &Core) -> i64 {
    let count = "SELECT count(*) FROM messages WHERE json_extract(notice, '$.event') = 'unread'";
    core.db().query_row(count, [], |row| row.get(0)).unwrap()
}

fn told_person(core: &Core) -> usize {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter(|event| event.stage == Stage::Core(UNREAD))
        .count()
}

/// Gives a message the time the case needs.
fn sent(core: &Core, id: &str, at: i64) {
    let moved = "UPDATE messages SET sent_at = ?2 WHERE id = ?1";
    assert_eq!(core.db().execute(moved, params![id, at]).unwrap(), 1);
}

/// A lead whose worker stopped `ago`, and the notice of it that nobody has read.
async fn unread(core: &Core, team: &mut Team, agent: &Agent, key: &str, ago: i64) -> (String, i64) {
    let mut lead = agent.leads(core, team).await;
    let (worker, work) = at_work(core, team, &mut lead, &format!("{key}-worker")).await;
    let notice = one_stop(core, &worker, &work);
    let at = now() - ago;
    sent(core, &notice, at);
    (notice, at)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_holds_an_unread_event_back_for_an_hour_and_its_end_begins_the_time_anew() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    team.starts(&core, "planner", "pm").await;

    // One turn for the whole hour.
    let busy = team.starts(&core, "busy", "lead").await;
    busy.begins(&core, "Give out the work");
    let (notice, at) = unread(&core, &mut team, &busy, "busy", 0).await;
    tick(&core, at + STEP);
    tick(&core, at + HOLD - 1);
    assert!(steps(&core, &notice).is_empty(), "it reads after its turn");
    let first = at + HOLD;
    tick(&core, first);
    tick(&core, first + STEP - 1);
    assert_eq!(steps(&core, &notice), [pm(first)]);
    tick(&core, first + STEP);
    assert_eq!(steps(&core, &notice), [pm(first), person(first + STEP)]);
    assert_eq!((told_pm(&core), told_person(&core)), (1, 1));

    // The turn ends ten minutes after the event.
    let ends = team.starts(&core, "ends", "lead").await;
    ends.begins(&core, "Give out the work");
    let (notice, at) = unread(&core, &mut team, &ends, "ends", 10 * MINUTE).await;
    ends.stops(&core);
    let end = ends.since(&core);
    tick(&core, at + STEP);
    tick(&core, end + STEP - 1);
    assert!(steps(&core, &notice).is_empty());
    let first = end + STEP;
    tick(&core, first);
    assert_eq!(steps(&core, &notice), [pm(first)]);
    // Another turn holds the second step back, until the hour is over.
    passed(end).await;
    ends.begins(&core, "Go on");
    tick(&core, first + STEP);
    tick(&core, at + HOLD - 1);
    assert_eq!(steps(&core, &notice).len(), 1);
    tick(&core, at + HOLD);
    assert_eq!(steps(&core, &notice), [pm(first), person(at + HOLD)]);
    assert_eq!((told_pm(&core), told_person(&core)), (2, 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dispatcher_whose_tab_waits_for_the_person_adds_a_row_and_no_second_notification() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    team.starts(&core, "planner", "pm").await;
    for (key, waits_with, notified) in [
        ("permission", Some("notifications.owner_permission"), 0),
        ("limit", Some("notifications.owner_limit"), 0),
        ("idle", None, 1),
    ] {
        let agent = team.starts(&core, key, "lead").await;
        agent.begins(&core, "Give out the work");
        let (notice, at) = unread(&core, &mut team, &agent, key, 0).await;
        match key {
            "permission" => {
                let ask = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
                agent.reports(&core, "PermissionRequest", ask);
            }
            "limit" => {
                agent.reports(&core, "StopFailure", json!({"error": "rate_limit"}));
                let idle = json!({"notification_type": "idle_prompt"});
                agent.reports(&core, "Notification", idle);
            }
            _ => agent.stops(&core),
        }
        if let Some(stage) = waits_with {
            until("the wait's own notification", || {
                let trace = core.trace.0.lock().unwrap();
                trace.iter().any(|event| event.stage == Stage::Core(stage))
            })
            .await;
        }
        tick(&core, at + HOLD);
        tick(&core, at + HOLD + STEP);
        let taken = [pm(at + HOLD), person(at + HOLD + STEP)];
        assert_eq!(steps(&core, &notice), taken, "{key}");
        assert_eq!(told_person(&core), notified, "{key}");
        // The person hears of it neither then nor later.
        tick(&core, at + 10 * HOLD);
        assert_eq!(steps(&core, &notice), taken, "{key}");
        assert_eq!(told_person(&core), notified, "{key}");
        if key == "limit" {
            // The next lead and its worker start on this account.
            has_room_again(&core, &team.account).await;
        }
    }
}

/// Event: a lead works for over an hour and never reads that its worker stopped, so the person is
/// told. Then its turn ends, and the same letter still lies there (waiting.md 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_that_went_up_during_a_turn_has_its_row_after_it_and_no_second_notification() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    // Without a PM the person hears of it once the hour is over.
    let agent = team.starts(&core, "lead", "lead").await;
    agent.begins(&core, "Give out the work");
    let (notice, at) = unread(&core, &mut team, &agent, "lead", 0).await;
    tick(&core, at + HOLD);
    assert_eq!(steps(&core, &notice), [person(at + HOLD)]);
    assert_eq!(told_person(&core), 1);

    agent.stops(&core);
    let service = core.service();
    let terminal = agent.terminal();
    let later = now() + 2 * MINUTE;
    assert!(service.pty.test_look_for_wait(&service, terminal, later));
    service.pty.test_unread_later(terminal, 10 * MINUTE);
    let told_idle = || {
        let trace = core.trace.0.lock().unwrap();
        let idle = Stage::Core("notifications.owner_idle_unread");
        trace.iter().filter(|event| event.stage == idle).count()
    };
    // More than two looks of the core at a tab, which come once a second.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let list = window.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == terminal).unwrap();
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_eq!((told_idle(), told_person(&core)), (0, 1));

    // Nobody has told the person of this one.
    let to = json!({"kind": "role", "role_id": agent.started["role"]["id"]});
    let letter = json!({"project_id": team.project, "to": to, "text": "The plan has changed"});
    let sent = team.owner.mutation("mail.send", letter, Uuid::now_v7());
    ok(&sent.await);
    until("the notice of the new letter", || told_idle() == 1).await;
}

fn notice_clock(core: &Core, notice: &str) -> (String, i64, Option<i64>) {
    core.db()
        .query_row(
            "SELECT state, sent_at, json_extract(notice, '$.again_at') FROM messages WHERE id = ?1",
            [notice],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
}

fn mailbox_launch(core: &Core, agent: &Agent, notice: &str) -> Generation {
    let adapter = agent.adapter(core);
    assert!(adapter.prompt_passed(), "the launch needs a first prompt");
    assert!(adapter.launch_mail.iter().any(|id| id == notice));
    assert!(adapter.turn.end.is_none());
    adapter
}

fn end_mailbox_turn(core: &Core, agent: &Agent, notice: &str) -> i64 {
    let adapter = mailbox_launch(core, agent, notice);
    assert_eq!(adapter.binding.state, AdapterState::Running);
    agent.stops(core);
    agent
        .adapter(core)
        .turn
        .end
        .expect("the client's Stop recorded the end of the mailbox turn")
        .at
}

/// tasks.md 3.2 rule 3: only a notice that was read comes once more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_read_yesterday_has_the_time_of_the_fresh_session_and_an_unread_one_keeps_its_own()
{
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    team.starts(&core, "planner", "pm").await;

    let agent = team.starts(&core, "read", "lead").await;
    let (notice, _) = unread(&core, &mut team, &agent, "read", 0).await;
    let read = agent.leads(&core, &team).await.inbox().await;
    assert_eq!(ids(&read), slice::from_ref(&notice));
    let state = || -> (String, Option<i64>) {
        let read = "SELECT state, json_extract(notice, '$.again_at') FROM messages WHERE id = ?1";
        core.db()
            .query_row(read, [&notice], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
    };
    // The core records what was read once the answer is written, so the reader is ahead of it. A
    // write or a stop of the agent before that leaves the notice unread.
    until("the delivery", || state().0 == "acked").await;
    sent(&core, &notice, now() - 10 * HOLD);
    let before = now();
    let agent = agent.comes_back(&core, &mut team, "new").await;
    let (queued, again) = state();
    let again = again.expect("the time it came once more");
    assert_eq!(queued, "queued");
    assert!((before..=now()).contains(&again));
    tick(&core, now());
    assert!(steps(&core, &notice).is_empty(), "nothing at once");
    // A role that starts afresh again and again gets no new time by it.
    passed(again).await;
    let agent = agent.comes_back(&core, &mut team, "new").await;
    assert_eq!(state(), ("queued".into(), Some(again)));
    let end = end_mailbox_turn(&core, &agent, &notice);
    assert_eq!(state(), ("queued".into(), Some(again)));
    tick(&core, again + STEP - 1);
    assert!(steps(&core, &notice).is_empty());
    tick(&core, again + STEP);
    assert!(steps(&core, &notice).is_empty());
    let first = end + STEP;
    tick(&core, first - 1);
    assert!(steps(&core, &notice).is_empty());
    tick(&core, first);
    tick(&core, first + MINUTE);
    assert_eq!(steps(&core, &notice), [pm(first)]);
    assert_eq!(told_pm(&core), 1);

    let agent = team.starts(&core, "never", "lead").await;
    let (notice, at) = unread(&core, &mut team, &agent, "never", 10 * MINUTE).await;
    let agent = agent.comes_back(&core, &mut team, "new").await;
    let end = end_mailbox_turn(&core, &agent, &notice);
    assert_eq!(notice_clock(&core, &notice), ("queued".into(), at, None));
    tick(&core, at + STEP - 1);
    assert!(steps(&core, &notice).is_empty());
    tick(&core, at + STEP);
    assert!(steps(&core, &notice).is_empty());
    let first = end + STEP;
    tick(&core, first - 1);
    assert!(steps(&core, &notice).is_empty());
    tick(&core, first);
    assert_eq!(steps(&core, &notice), [pm(first)]);
    assert_eq!(told_pm(&core), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mailbox_launch_holds_either_notice_only_until_the_hour() {
    for (key, reports_turn) in [
        ("read", true),
        ("never", true),
        ("read", false),
        ("never", false),
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::of(&core).await;
        team.starts(&core, "planner", "pm").await;
        let agent = team.starts(&core, key, "lead").await;
        let (notice, at) = unread(&core, &mut team, &agent, key, 10 * MINUTE).await;
        let (agent, original, again) = if key == "read" {
            let read = agent.leads(&core, &team).await.inbox().await;
            assert_eq!(ids(&read), slice::from_ref(&notice));
            until("the delivery", || notice_clock(&core, &notice).0 == "acked").await;
            let original = now() - 10 * HOLD;
            sent(&core, &notice, original);
            let agent = agent.comes_back(&core, &mut team, "new").await;
            let again = notice_clock(&core, &notice)
                .2
                .expect("the time it came once more");
            passed(again).await;
            (agent, original, Some(again))
        } else {
            (agent, at, None)
        };
        let oldest = again.unwrap_or(original);
        let agent = agent.relaunches(&core, &mut team, "new").await;
        if reports_turn {
            agent.begins_session(&core, "startup");
            let prompt = agent
                .launch
                .args
                .windows(2)
                .find(|args| args[0] == "--")
                .expect("the launch carries a first prompt");
            agent.begins(&core, &prompt[1]);
        }
        let expected = if reports_turn {
            AdapterState::Running
        } else {
            AdapterState::Starting
        };
        let case = format!("{key}, {expected:?}");
        let adapter = mailbox_launch(&core, &agent, &notice);
        assert_eq!(adapter.binding.state, expected, "{case}");
        assert_eq!(adapter.began_turn(), reports_turn, "{case}");
        assert_eq!(
            notice_clock(&core, &notice),
            ("queued".into(), original, again)
        );

        tick(&core, oldest + STEP);
        assert!(steps(&core, &notice).is_empty(), "{case}");
        tick(&core, oldest + HOLD - 1);
        assert!(steps(&core, &notice).is_empty(), "{case}");
        assert_eq!(told_pm(&core), 0, "{case}");
        assert_eq!(agent.adapter(&core).binding.state, expected, "{case}");
        assert!(agent.adapter(&core).turn.end.is_none(), "{case}");

        let first = oldest + HOLD;
        tick(&core, first);
        assert_eq!(steps(&core, &notice), [pm(first)], "{case}");
        assert_eq!(told_pm(&core), 1, "{case}");
        tick(&core, first + 1);
        assert_eq!(steps(&core, &notice), [pm(first)], "{case}");
        assert_eq!(told_pm(&core), 1, "{case}");
    }
}

fn told_idle(core: &Core) -> usize {
    let trace = core.trace.0.lock().unwrap();
    let idle = Stage::Core("notifications.owner_idle_unread");
    trace.iter().filter(|event| event.stage == idle).count()
}

/// The turn is over, the row of the unread letter stands, and it has stood for longer than the five
/// minutes of its notice.
async fn stands_unread_for_long(core: &Core, agent: &Agent) {
    agent.stops(core);
    let service = core.service();
    service
        .pty
        .test_look_for_wait(&service, agent.terminal(), now() + 2 * MINUTE);
    service.pty.test_unread_later(agent.terminal(), 10 * MINUTE);
}

/// More than two looks of the core at a tab, which come once a second.
async fn looked_twice() {
    tokio::time::sleep(Duration::from_millis(2_500)).await;
}

/// Event: a lead has not read that its worker stopped. The person is told of the idle agent, writes
/// to it, and it works for over an hour and still does not read. Or the hour comes first and the
/// turn ends after it. One letter gives the person one notice (waiting.md 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_unread_letter_gives_the_person_one_notice_whichever_way_comes_first() {
    for (idle_first, joins) in [(true, false), (false, false), (true, true)] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::of(&core).await;
        let agent = team.starts(&core, "lead", "lead").await;
        agent.begins(&core, "Give out the work");
        let (notice, at) = unread(&core, &mut team, &agent, "lead", 0).await;
        if idle_first {
            stands_unread_for_long(&core, &agent).await;
            until("the notice of the idle agent", || told_idle(&core) == 1).await;
            agent.begins(&core, "Go on");
            if joins {
                // A letter that the person was not told of still gives its notice.
                let mut lead = agent.leads(&core, &team).await;
                let (worker, work) = at_work(&core, &mut team, &mut lead, "second").await;
                sent(&core, &one_stop(&core, &worker, &work), at);
            }
        }
        tick(&core, at + HOLD);
        assert_eq!(steps(&core, &notice), [person(at + HOLD)]);
        let both = told_idle(&core) + told_person(&core);
        let expected = if joins { 2 } else { 1 };
        assert_eq!(both, expected, "idle first: {idle_first}, joins: {joins}");

        // Another turn that does not read it brings no notice either.
        stands_unread_for_long(&core, &agent).await;
        looked_twice().await;
        let both = told_idle(&core) + told_person(&core);
        assert_eq!(both, expected, "idle first: {idle_first}, joins: {joins}");
    }
}

/// Event: the row of an unread letter stands, its five minutes not yet over, when the step to the
/// person comes: each new letter gives the row five minutes of its own. Nobody has told them of
/// this one, so the step does, and it is the one notice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_that_comes_before_the_notice_of_the_idle_agent_tells_the_person_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::of(&core).await;
    // Without a PM the person hears of it once the hour is over.
    let agent = team.starts(&core, "lead", "lead").await;
    agent.begins(&core, "Give out the work");
    let (notice, at) = unread(&core, &mut team, &agent, "lead", 0).await;
    agent.stops(&core);
    let service = core.service();
    let later = now() + 2 * MINUTE;
    assert!(
        service
            .pty
            .test_look_for_wait(&service, agent.terminal(), later)
    );
    tick(&core, at + HOLD);
    assert_eq!(steps(&core, &notice), [person(at + HOLD)]);
    assert_eq!((told_idle(&core), told_person(&core)), (0, 1));

    // The five minutes of the row pass.
    service.pty.test_unread_later(agent.terminal(), 10 * MINUTE);
    looked_twice().await;
    assert_eq!((told_idle(&core), told_person(&core)), (0, 1));
}
