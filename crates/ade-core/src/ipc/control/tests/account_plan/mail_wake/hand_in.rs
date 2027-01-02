//! The stop after a hand-in on OpenCode (tasks.md 2.2). OpenCode reports no end of a turn, so the
//! core keeps that stop itself and reads the end from the tab's own server.
use std::net::Shutdown;

use super::{commands::hands_in, *};

/// A worker that has handed its task in, inside the turn that did it.
struct HandedIn {
    lead: Lead,
    ade: Client,
    boss: Client,
    task: Value,
}

impl HandedIn {
    async fn worker() -> Self {
        Self::after(|_| {}).await
    }

    /// The same, after `before` happened in the turn.
    async fn after(before: impl FnOnce(&Lead)) -> Self {
        let mut lead = Lead::of("worker").await;
        let (mut ade, _) = lead.core.capability(&lead.server.process(0)).await;
        lead.begins().await;
        before(&lead);
        let (boss, task) = hands_in(&mut lead, &mut ade).await;
        // The core takes the stop up once the hand-in is answered.
        wait("the kept stop", || {
            lead.listed_as_running_on().then_some(())
        })
        .await;
        Self {
            lead,
            ade,
            boss,
            task,
        }
    }

    /// The same task once more, for the same worker.
    async fn dispatches_again(&mut self) -> Value {
        let again = again(&self.task, &self.lead.role);
        let response = self
            .boss
            .mutation("task.dispatch", again, Uuid::now_v7())
            .await;
        ok(&response).clone()
    }
}

fn again(task: &Value, role: &str) -> Value {
    json!({"task_id": task, "purpose": "work", "note": "Once more",
        "to": {"kind": "role", "role_id": role}})
}

impl Lead {
    /// The worker's mark in `role.list`, as the core has it.
    fn listed_as_running_on(&self) -> bool {
        let service = self.core.service();
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let mut role = store.role(&self.role).unwrap().unwrap();
        service.pty.live_role_view(&store, &mut role);
        role.control.unwrap().runs_after_hand_in
    }

    /// The person's answer to the request, as the server tells it, with the time it took it.
    fn replies(&self, at: i64) {
        let event = json!({"type": "permission.replied", "created": at,
            "data": {"sessionID": SESSION, "requestID": "per_one", "reply": "once"}});
        let mut seen = self.server.0.lock().unwrap();
        seen.permissions.clear();
        let events = seen.events.as_mut().expect("the core listens");
        write!(events, "data: {event}\n\n").unwrap();
    }

    /// How often whoever gave the task out was told that the worker runs on.
    fn told(&self) -> i64 {
        let key = self.started["role"]["key"].as_str().unwrap();
        let line = format!(
            "{key} still runs after its hand-in. Give it the next task, or stop it with: ade role \
             stop {key}"
        );
        let count = "SELECT count(*) FROM messages WHERE text = ?1 AND to_role_id <> ?2";
        self.core
            .db()
            .query_row(count, [line.as_str(), self.role.as_str()], |row| row.get(0))
            .unwrap()
    }

    async fn is_told_once(&self) {
        wait("the line to the dispatcher", || {
            (self.told() == 1).then_some(())
        })
        .await;
    }

    fn stored_stops(&self) -> i64 {
        let count = "SELECT count(*) FROM task_return_stops";
        self.core
            .db()
            .query_row(count, [], |row| row.get(0))
            .unwrap()
    }

    /// As if the hand-in were this much older.
    fn waited(&self, by: i64) {
        let service = self.core.service();
        service.pty.test_hand_in_later(&self.terminal, by);
    }

    fn bound(&self) -> i64 {
        self.core.service().worker_ended_quiet_ms
    }

    fn types(&self, data: &[u8]) {
        let service = self.core.service();
        service.pty.test_type(&self.terminal, data);
    }

    async fn stop_acts_at_once(&mut self) {
        let args = stop(&self.started);
        let stopped = self
            .owner
            .mutation("agent.stop", args, Uuid::now_v7())
            .await;
        assert_ne!(ok(&stopped)["outcome"], "pending", "{stopped}");
    }

    /// The stop is held where the core has judged it due and has not fenced the terminal. Gives
    /// what waits for that point and what lets the core go on.
    fn holds_the_stop(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (reached, is_reached) = mpsc::channel();
        let (go_on, waits) = mpsc::channel();
        let service = self.core.service();
        service.pty.test_hold_kept_stop(&self.terminal, move || {
            let _ = reached.send(());
            let _ = waits.recv_timeout(BOUND);
        });
        (is_reached, go_on)
    }
}

/// Event: the worker's hand-in stands and its turn's end never comes. The lead's `ade role stop`
/// and its next task must not wait, and it hears once that the worker is still there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dispatcher_hears_once_that_a_worker_on_opencode_still_runs() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    // Nothing is stored that a stop, a dispatch or a restart could wait for.
    assert_eq!(at.lead.stored_stops(), 0);
    at.lead.waited(at.lead.bound() - 10_000);
    at.lead.runs_on().await;
    assert_eq!(at.lead.told(), 0);
    at.lead.waited(10_000);
    at.lead.is_told_once().await;
    at.lead.waited(at.lead.bound());
    at.lead.runs_on().await;
    assert_eq!(at.lead.told(), 1);
    at.lead.stop_acts_at_once().await;
}

/// Event: the server stops answering after the hand-in, or ends while the tab lives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_is_gone_holds_no_stop_and_no_next_task() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    {
        let mut seen = at.lead.server.0.lock().unwrap();
        seen.gone = true;
        let events = seen.events.take().expect("the core listens");
        events.shutdown(Shutdown::Both).unwrap();
    }
    at.lead.reaches(AdapterState::Unknown).await;
    at.lead.waited(at.lead.bound());
    at.lead.is_told_once().await;
    let given = at.dispatches_again().await;
    assert!(given["queued_dispatch"].is_null(), "{given}");
    assert!(given["assignment_id"].is_string(), "{given}");
    at.lead.stop_acts_at_once().await;
}

/// Event: the person writes in the tab after the hand-in. The worker is theirs now: nothing stops
/// it, and its mail wakes it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_after_the_hand_in_leaves_an_opencode_worker_running() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    at.lead.types(b"and the other count\r");
    at.lead.runs_on().await;
    at.lead.later(QUIET);
    at.lead.ends("succeeded").await;
    at.lead.runs_on().await;
    at.lead.waited(at.lead.bound());
    at.lead.runs_on().await;
    assert_eq!(at.lead.told(), 0);
    assert!(at.lead.listed_as_running_on());
    at.lead.letter();
    at.lead.hears(1).await;
    at.lead.stop_acts_at_once().await;
}

/// Event: the person had begun a line and had not sent it when the worker handed in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsent_line_leaves_an_opencode_worker_running() {
    if !starts() {
        return;
    }
    let at = HandedIn::after(|lead| {
        lead.types(b"half a line");
        lead.later(QUIET);
    })
    .await;
    at.lead.ends("succeeded").await;
    at.lead.runs_on().await;
    assert!(at.lead.listed_as_running_on());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_middle_press_leaves_an_opencode_worker_running() {
    if !starts() {
        return;
    }
    let at = HandedIn::after(|lead| {
        lead.types(b"\x1b[<1;7;9M");
        lead.later(QUIET);
    })
    .await;
    at.lead.ends("succeeded").await;
    at.lead.runs_on().await;
    assert!(at.lead.listed_as_running_on());
}

/// Event: the person sends a line just before the hand-in. OpenCode can take it up after the
/// turn, so the stop waits until they have done nothing for ten seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_stop_waits_for_ten_quiet_seconds() {
    if !starts() {
        return;
    }
    let at = HandedIn::after(|lead| lead.types(b"one more\r")).await;
    at.lead.ends("succeeded").await;
    at.lead.runs_on().await;
    at.lead.later(QUIET);
    at.lead.stops().await;
}

/// Event: after the hand-in the agent asks for a permission, and the person answers it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_after_the_hand_in_leaves_an_opencode_worker_running() {
    if !starts() {
        return;
    }
    let at = HandedIn::worker().await;
    at.lead.server.0.lock().unwrap().permissions = vec![json!({"id": "per_one"})];
    at.lead.reaches(AdapterState::WaitingApproval).await;
    at.lead.runs_on().await;
    // The question gives the stop up, so nothing is told after the bound: the line in
    // `ade role list` says it.
    at.lead.waited(at.lead.bound());
    at.lead.runs_on().await;
    assert_eq!(at.lead.told(), 0);
    at.lead.server.0.lock().unwrap().permissions.clear();
    at.lead.later(QUIET);
    at.lead.ends("succeeded").await;
    at.lead.later(QUIET);
    at.lead.runs_on().await;
    assert!(at.lead.listed_as_running_on());
}

/// A worker whose client asked before the hand-in command ran, and that has handed in while the
/// core still finds the request open. Gives it and the time the hand-in was not yet accepted.
async fn handed_in_past_a_request() -> (Lead, Client, i64) {
    let mut lead = Lead::of("worker").await;
    let (mut ade, _) = lead.core.capability(&lead.server.process(0)).await;
    lead.begins().await;
    lead.server.0.lock().unwrap().permissions = vec![json!({"id": "per_one"})];
    lead.reaches(AdapterState::WaitingApproval).await;
    let before = now();
    let _boss = hands_in(&mut lead, &mut ade).await;
    wait("the kept stop", || {
        lead.listed_as_running_on().then_some(())
    })
    .await;
    // The core looks several times while its state still shows the request.
    lead.runs_on().await;
    (lead, ade, before)
}

/// Event: with permissions set to ask, the person allows the hand-in command itself with a click in
/// the client's window. After the hand-in was accepted the core finds the request gone, and only
/// then hears of the answer. It goes by the time of the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_early_yes_that_is_heard_late_does_not_keep_an_opencode_worker() {
    if !starts() {
        return;
    }
    let (lead, _ade, before) = handed_in_past_a_request().await;
    lead.server.0.lock().unwrap().permissions.clear();
    lead.reaches(AdapterState::Running).await;
    lead.replies(before);
    lead.runs_on().await;
    lead.later(QUIET);
    lead.server.turn(false, "succeeded");
    lead.stops().await;
}

/// Event: the same, and the person's yes comes after the hand-in was accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_after_the_hand_in_leaves_an_opencode_worker_running() {
    if !starts() {
        return;
    }
    let (lead, _ade, _) = handed_in_past_a_request().await;
    lead.replies(now());
    lead.reaches(AdapterState::Running).await;
    lead.runs_on().await;
    lead.later(QUIET);
    lead.ends("succeeded").await;
    lead.runs_on().await;
    assert!(lead.listed_as_running_on());
}

/// Event: the same, and the answer never reaches the core, as when its event stream drops. Nothing
/// says when it was given, so the worker stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_goes_without_its_answer_keeps_an_opencode_worker() {
    if !starts() {
        return;
    }
    let (lead, _ade, _) = handed_in_past_a_request().await;
    lead.server.0.lock().unwrap().permissions.clear();
    lead.reaches(AdapterState::Running).await;
    lead.later(QUIET);
    lead.ends("succeeded").await;
    lead.runs_on().await;
    assert!(lead.listed_as_running_on());
}

/// Event: a request went without its answer before the hand-in. It says nothing of this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_went_before_the_hand_in_keeps_no_opencode_worker() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("worker").await;
    let (mut ade, _) = lead.core.capability(&lead.server.process(0)).await;
    lead.begins().await;
    lead.server.0.lock().unwrap().permissions = vec![json!({"id": "per_one"})];
    lead.reaches(AdapterState::WaitingApproval).await;
    lead.server.0.lock().unwrap().permissions.clear();
    lead.reaches(AdapterState::Running).await;
    let _boss = hands_in(&mut lead, &mut ade).await;
    wait("the kept stop", || {
        lead.listed_as_running_on().then_some(())
    })
    .await;
    lead.later(QUIET);
    lead.server.turn(false, "succeeded");
    lead.stops().await;
}

/// Event: after the end of the turn another one has begun on the server, and the core has not heard
/// of that start yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_the_server_already_runs_again_keeps_an_opencode_worker() {
    if !starts() {
        return;
    }
    let at = HandedIn::after(|lead| lead.types(b"one more\r")).await;
    at.lead.ends("succeeded").await;
    at.lead.server.0.lock().unwrap().runs = true;
    at.lead.later(QUIET);
    at.lead.runs_on().await;
    at.lead.server.turn(false, "succeeded");
    at.lead.stops().await;
}

/// Events: the end of the turn is lost, and then a subagent's session ends and the session is
/// compacted. Neither is the end of the turn that handed in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagents_end_and_a_compaction_stop_nothing() {
    if !starts() {
        return;
    }
    let at = HandedIn::worker().await;
    at.lead.server.0.lock().unwrap().runs = false;
    at.lead.reaches(AdapterState::WaitingInput).await;
    let helper = json!({"sessionID": "ses_helper"});
    at.lead.server.tells("session.execution.succeeded", &helper);
    let session = json!({"sessionID": SESSION});
    at.lead.server.tells("session.compaction.ended", &session);
    at.lead.runs_on().await;
    at.lead.server.turn(false, "succeeded");
    at.lead.stops().await;
}

/// Events: the turn with the accepted hand-in is cut off, and a later one fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_after_the_hand_in_stops_an_opencode_worker() {
    if !starts() {
        return;
    }
    let at = HandedIn::worker().await;
    // The hand-in was accepted before anything failed: the worker holds no task.
    {
        let shared = at.lead.core.service().store_handle().unwrap();
        let held = shared.lock().unwrap().task_busy_role(&at.lead.role);
        assert_eq!(held.unwrap(), None);
    }
    at.lead.ends("interrupted").await;
    at.lead.runs_on().await;
    at.lead.begins().await;
    at.lead.server.turn(false, "failed");
    at.lead.stops().await;
}

/// Events: an end comes without its time, and one with a time from before the hand-in. Neither
/// proves that the turn with the hand-in is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_that_is_not_the_hand_ins_stops_nothing() {
    if !starts() {
        return;
    }
    let mut lead = Lead::of("worker").await;
    let (mut ade, _) = lead.core.capability(&lead.server.process(0)).await;
    lead.begins().await;
    let before = now();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let _boss = hands_in(&mut lead, &mut ade).await;
    wait("the kept stop", || {
        lead.listed_as_running_on().then_some(())
    })
    .await;
    for created in [None, Some(before)] {
        let mut event = json!({"type": "session.execution.succeeded",
            "data": {"sessionID": SESSION}});
        if let Some(created) = created {
            event["created"] = json!(created);
        }
        {
            let mut seen = lead.server.0.lock().unwrap();
            seen.runs = false;
            let events = seen.events.as_mut().expect("the core listens");
            write!(events, "data: {event}\n\n").unwrap();
        }
        lead.reaches(AdapterState::WaitingInput).await;
        lead.runs_on().await;
        lead.begins().await;
    }
}

/// Event: a letter lies unread when the turn with the hand-in ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_starts_no_turn_before_a_kept_stop() {
    if !starts() {
        return;
    }
    let at = HandedIn::worker().await;
    at.lead.letter();
    at.lead.server.turn(false, "succeeded");
    at.lead.stops().await;
    let notices = at.lead.server.0.lock().unwrap().notices.clone();
    assert!(notices.is_empty(), "{notices:?}");
}

/// Event: the next task comes while the turn with the hand-in still ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_next_task_before_the_stop_keeps_an_opencode_worker() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    let given = at.dispatches_again().await;
    assert!(given["queued_dispatch"].is_null(), "{given}");
    at.lead.ends("succeeded").await;
    at.lead.runs_on().await;
    assert!(!at.lead.listed_as_running_on());
    // Its mail brings the task.
    at.lead.hears(1).await;
}

/// Event: the core restarts between the hand-in and the stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_between_hand_in_and_stop_leaves_nothing_pending() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    at.lead.core.restart();
    at.lead.core.owner().await;
    assert!(!at.lead.runs());
    assert_eq!(at.lead.stored_stops(), 0);
    assert_eq!(at.lead.told(), 0);
}

/// Event: the person's key arrives while the core carries the stop out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_during_the_kept_stop_wins_whole() {
    if !starts() {
        return;
    }
    let at = HandedIn::worker().await;
    let (reached, go_on) = at.lead.holds_the_stop();
    at.lead.server.turn(false, "succeeded");
    reached.recv_timeout(BOUND).expect("the stop becomes due");
    at.lead.types(b"wait");
    // The key is written before the core goes on: bytes still queued would hold the fence too.
    tokio::time::sleep(LOOKS).await;
    go_on.send(()).unwrap();
    at.lead.runs_on().await;
    assert_eq!(at.lead.stored_stops(), 0);
}

/// Event: the review asked for changes, and the lead's dispatch of them arrives while the core
/// carries the worker's stop out. The dispatch finds the agent ending and starts it again with the
/// fixes, as for the other clients.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fixes_that_come_during_the_kept_stop_start_the_worker_again() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    let (reached, go_on) = at.lead.holds_the_stop();
    at.lead.server.turn(false, "succeeded");
    reached.recv_timeout(BOUND).expect("the stop becomes due");
    let again = again(&at.task, &at.lead.role);
    let mut boss = at.boss;
    let asked =
        tokio::spawn(async move { boss.mutation("task.dispatch", again, Uuid::now_v7()).await });
    // Time to reach the store that the stop holds.
    thread::sleep(Duration::from_millis(500));
    go_on.send(()).unwrap();
    let response = asked.await.unwrap();
    let result = ok(&response);
    assert!(result["assignment_id"].is_null(), "{response}");
    assert_eq!(
        result["queued_dispatch"]["reason"], "author_running",
        "{response}"
    );
    at.lead.stops().await;
    started_again(&mut at.lead, &at.task).await;
    assert_eq!(at.ade.read().await["code"], "capability_revoked");
}

/// Event: a review of the report asks for changes after the worker has stopped. The lead's
/// dispatch of the fixes starts it again, as for the other clients.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verdict_of_changes_starts_the_stopped_opencode_worker_again() {
    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    at.lead.server.turn(false, "succeeded");
    at.lead.stops().await;
    let claude = "SELECT id FROM accounts WHERE client = 'claude_code'";
    let account: String = at
        .lead
        .core
        .db()
        .query_row(claude, [], |row| row.get(0))
        .unwrap();
    let project = at.lead.project.clone();
    let (reviewer, launch) = at
        .lead
        .core
        .launch(
            &mut at.lead.owner,
            &project,
            &account,
            "reviewer",
            "reviewer",
        )
        .await;
    let mut reviewer_ade = at.lead.core.capability(&launch).await.0;
    let policy = at
        .lead
        .owner
        .req("task.policy.get", json!({"project_id": project}))
        .await;
    let mut policy = ok(&policy)["policy"].clone();
    policy["independence"] = json!("role");
    let policy = json!({"project_id": project, "policy": policy});
    ok(&at.lead.owner.req("task.policy.set", policy).await);
    let read = at
        .boss
        .req("task.get", json!({"task": {"task_id": at.task}}))
        .await;
    let report = ok(&read)["task"]["report_id"].clone();
    let review = json!({"task_id": at.task, "purpose": "review", "note": "Check the report",
        "to": {"kind": "role", "role_id": reviewer["role"]["id"]}});
    ok(&at
        .boss
        .mutation("task.dispatch", review, Uuid::now_v7())
        .await);
    let verdict = json!({"task_id": at.task, "of": {"kind": "report", "report_id": report},
        "verdict": "changes", "report": "One point",
        "findings": [{"severity": "blocking", "trigger": "observed", "text": "Fix the count"}]});
    ok(&reviewer_ade
        .mutation("review.submit", verdict, Uuid::now_v7())
        .await);
    let fixes = again(&at.task, &at.lead.role);
    ok(&at
        .boss
        .mutation("task.dispatch", fixes, Uuid::now_v7())
        .await);
    started_again(&mut at.lead, &at.task).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_takes_the_queued_brief_once_and_leaves_no_copy_after_exit() {
    use crate::{
        store::tasks::Inbox,
        wire::tasks::{TaskHolder, TaskMailDeliveryState},
    };

    if !starts() {
        return;
    }
    let mut at = HandedIn::worker().await;
    at.lead.server.turn(false, "succeeded");
    at.lead.stops().await;
    let given = at.dispatches_again().await;
    assert!(given["queued_dispatch"].is_object(), "{given}");
    started_again(&mut at.lead, &at.task).await;
    let lead = &mut at.lead;
    let tab = json!([{"terminal_id":lead.terminal,"generation":2}]);
    let answer = lead
        .owner
        .req(
            "terminal.wait",
            json!({
                "watch":tab, "until":["brief_running"], "wait_ms":8000,
            }),
        )
        .await;
    assert_eq!(
        ok(&answer)["met"][0]["condition"],
        "brief_running",
        "{answer}"
    );
    assert_eq!(ok(&answer)["tabs"][0]["launch"]["evidence"], "accepted");
    assert_eq!(lead.server.0.lock().unwrap().messages, 2);
    let list = at
        .boss
        .req(
            "mail.list",
            json!({
                "project_id":lead.project, "task_id":at.task,
                "holder":{"kind":"role","role_id":lead.role},
            }),
        )
        .await;
    let record = ok(&list)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|letter| {
            letter["notice"]["event"] == "dispatched"
                && letter["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Once more"))
        })
        .expect("the queued dispatch has a record");
    assert_eq!(record["delivery"]["state"], "acked");
    let id = record["id"].as_str().unwrap();
    let mut args = stop(&lead.started);
    args["expect_generation"] = json!(2);
    ok(&lead
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await);
    let ended = lead
        .owner
        .req(
            "terminal.wait",
            json!({
                "watch":tab, "until":["ended"], "wait_ms":5000,
            }),
        )
        .await;
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    let shared = lead.core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    assert_eq!(
        store.mail(id).unwrap().unwrap().delivery.state,
        TaskMailDeliveryState::Acked
    );
    let holder = TaskHolder::Role {
        role_id: lead.role.clone(),
    };
    let inbox = Inbox {
        project_id: &lead.project,
        holder: &holder,
        task_id: at.task.as_str(),
    };
    let messages = store.mail_open(inbox, false, u64::MAX, &[]).unwrap();
    assert!(messages.iter().all(|letter| letter.id != id));
}

/// The server is ready to answer the second launch, but the watcher has not
/// yet seen its answer. Keep the reply back until the chosen writer is fenced.
struct HeldPrompt {
    server: Arc<Server>,
}

impl Drop for HeldPrompt {
    fn drop(&mut self) {
        self.server
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .held = None;
    }
}

async fn held_brief() -> (HandedIn, HeldPrompt, String) {
    let mut at = HandedIn::worker().await;
    at.lead.server.turn(false, "succeeded");
    at.lead.stops().await;
    let prompt = HeldPrompt {
        server: at.lead.server.clone(),
    };
    {
        let mut seen = prompt.server.0.lock().unwrap();
        drop(seen.events.take());
        seen.waiting = 0;
        seen.held = Some("/api/session/ses_fixture/prompt");
    }
    let given = at.dispatches_again().await;
    assert!(given["queued_dispatch"].is_object(), "{given}");
    started_again(&mut at.lead, &at.task).await;
    let lead = &at.lead;
    // The event stream can show the turn before the HTTP answer comes back.
    wait(
        "the second server subscribed and its prompt is parked",
        || {
            let seen = lead.server.0.lock().unwrap();
            (seen.servers.len() == 2
                && seen.events.is_some()
                && seen.waiting == 1
                && seen.messages == 1)
                .then_some(())
        },
    )
    .await;
    lead.server.turn(true, "started");
    let shared = lead.core.service().store_handle().unwrap();
    wait("the resumed session before the server answers", || {
        let state = shared
            .lock()
            .unwrap()
            .claude_generation(&lead.terminal, 2)
            .unwrap()?;
        (state.binding.session.resumable && state.binding.state == AdapterState::Running)
            .then_some(())
    })
    .await;
    let id: String = lead
        .core
        .db()
        .query_row(
            "SELECT id FROM messages WHERE task_id = ?1 AND to_role_id = ?2
         AND json_extract(notice, '$.event') = 'dispatched'
         AND delivered_terminal_id = ?3 AND delivered_generation = 2
         AND state = 'delivered' AND deliveries = 0",
            params![at.task.as_str(), lead.role, lead.terminal],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(lead.server.0.lock().unwrap().messages, 1);
    (at, prompt, id)
}

/// The writer holds the lifecycle fence. Let the real HTTP reply reach the
/// monitor, then hold SQLite's write lock across the first settlement attempt.
async fn refuse_settlement(lead: &Lead, prompt: HeldPrompt) -> Connection {
    drop(prompt);
    wait("the server took the second brief", || {
        (lead.server.0.lock().unwrap().messages == 2).then_some(())
    })
    .await;
    // The server counts the request just before writing its reply. Give the
    // monitor its normal observation interval while the writer stays parked.
    tokio::time::sleep(LOOKS).await;
    let held = lead.core.db();
    held.execute_batch("BEGIN IMMEDIATE;").unwrap();
    held
}

async fn check_retry_and_next_start(lead: &mut Lead, id: &str) {
    use crate::wire::tasks::TaskMailDeliveryState;
    let watch = json!([{"terminal_id":lead.terminal,"generation":2}]);
    let ended = lead
        .owner
        .req(
            "terminal.wait",
            json!({
                "watch":watch, "until":["ended"], "wait_ms":5000
            }),
        )
        .await;
    assert_eq!(ok(&ended)["met"][0]["condition"], "ended", "{ended}");
    let shared = lead.core.service().store_handle().unwrap();
    let read = || shared.lock().unwrap().mail(id).unwrap().unwrap();
    let after = read();
    lead.server.0.lock().unwrap().runs = false;
    let next = lead
        .owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":lead.role, "expect_generation":2, "session":"resume"
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&next)["terminal"]["generation"], 3);
    wait("the third server", || {
        (lead.server.0.lock().unwrap().servers.len() == 3).then_some(())
    })
    .await;
    tokio::time::sleep(LOOKS).await;
    assert_eq!(after.delivery.state, TaskMailDeliveryState::Acked);
    assert_eq!(after.delivery.deliveries, 1);
    assert_eq!(read().delivery.state, TaskMailDeliveryState::Acked);
    assert_eq!(read().delivery.deliveries, 1);
    assert_eq!(lead.server.0.lock().unwrap().messages, 2);
    let mail = shared.lock().unwrap().role_queued_mail(&lead.role).unwrap();
    assert!(mail.iter().all(|row| row.id != id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_retries_a_busy_settlement_on_the_adapter_tick() {
    if !starts() {
        return;
    }
    let (mut at, prompt, id) = held_brief().await;
    let lead = &mut at.lead;
    let (parked, waiting) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    lead.core
        .service()
        .pty
        .pause_before_adapter_store(&lead.terminal, move || {
            if parked.send(()).is_ok() {
                let _ = release.recv_timeout(BOUND);
            }
        });
    waiting.recv_timeout(BOUND).unwrap();
    let held = refuse_settlement(lead, prompt).await;
    let since = lead.core.trace.0.lock().unwrap().len();
    resume.send(()).unwrap();
    wait("the adapter write refused by the held store", || {
        lead.core.trace.0.lock().unwrap()[since..]
            .iter()
            .any(|event| event.stage == Stage::Core("adapter.update_failed"))
            .then_some(())
    })
    .await;
    held.execute_batch("ROLLBACK;").unwrap();
    let answer = lead
        .owner
        .req(
            "terminal.wait",
            json!({
                "watch":[{"terminal_id":lead.terminal,"generation":2}],
                "until":["brief_running"], "wait_ms":4000
            }),
        )
        .await;
    let launch = &ok(&answer)["tabs"][0]["launch"];
    let mut args = stop(&lead.started);
    args["expect_generation"] = json!(2);
    ok(&lead
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await);
    check_retry_and_next_start(lead, &id).await;
    assert_eq!(launch["evidence"], "accepted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_retries_a_busy_settlement_when_writing_the_end() {
    use crate::pty::tests_hook;
    if !starts() {
        return;
    }
    let (mut at, prompt, id) = held_brief().await;
    let lead = &mut at.lead;
    struct OpenOnDrop(Arc<tests_hook::Gate>);
    impl Drop for OpenOnDrop {
        fn drop(&mut self) {
            self.0.open();
        }
    }
    let ending = OpenOnDrop(tests_hook::park_at(
        "after stopping before end write",
        &lead.terminal,
    ));
    let retry = OpenOnDrop(tests_hook::park_at(
        "before monitor retries end",
        &lead.terminal,
    ));
    let mut owner = lead.core.owner().await;
    let mut args = stop(&lead.started);
    args["expect_generation"] = json!(2);
    let stopped =
        tokio::spawn(async move { owner.mutation("agent.stop", args, Uuid::now_v7()).await });
    assert!(
        ending.0.parks_within(BOUND),
        "the stop holds the lifecycle fence"
    );
    let held = refuse_settlement(lead, prompt).await;
    drop(ending);
    let refused = retry.0.parks_within(BOUND);
    held.execute_batch("ROLLBACK;").unwrap();
    drop(retry);
    assert!(refused, "the end was retained for the monitor");
    let _ = stopped.await.unwrap();
    check_retry_and_next_start(lead, &id).await;
}

/// The queued dispatch is admitted, after the owner's yes where it asks for one, and the worker
/// runs again in its session.
async fn started_again(lead: &mut Lead, task: &Value) {
    let mut owner = lead.core.owner().await;
    let second = async {
        loop {
            let project = json!({"project_id": lead.project});
            let asked = owner.req("control.approval.list", project).await;
            for approval in ok(&asked)["approvals"].as_array().unwrap() {
                if approval["state"] == "pending" {
                    let decided = json!({"approval_id": approval["id"], "decision": "approve"});
                    ok(&owner.req("control.approval.decide", decided).await);
                }
            }
            let read = owner
                .req("task.get", json!({"task": {"task_id": task}}))
                .await;
            let assignments = ok(&read)["task"]["assignments"].as_array().unwrap();
            let open = assignments.iter().any(|assignment| {
                assignment["state"] == "open" && assignment["holder"]["role_id"] == lead.role
            });
            if open {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(BOUND, second)
        .await
        .expect("the worker is started again");
    let shared = lead.core.service().store_handle().unwrap();
    let adapter = shared
        .lock()
        .unwrap()
        .claude_generation(&lead.terminal, 2)
        .unwrap()
        .expect("a second generation of the tab");
    assert_eq!(adapter.binding.session.id.as_deref(), Some(SESSION));
}
