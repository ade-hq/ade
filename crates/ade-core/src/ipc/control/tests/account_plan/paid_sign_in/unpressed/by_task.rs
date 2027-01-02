//! A task that is given to a role at rest takes its session up again (docs/contracts/tasks.md 2.2). That
//! is a start like the others, so who pays there is asked before it (docs/contracts/accounts.md 4.4).
use super::*;

mod unknown_charges;
mod unnamed_token;

/// `by` gives the role a task.
async fn given(case: &Case, by: &mut Client, role: &Value) -> Value {
    let task = json!({"project_id": case.project, "kind": "research", "title": "Count the rows"});
    let created = by.mutation("task.create", task, Uuid::now_v7()).await;
    let given = json!({"task_id": ok(&created)["task"]["id"], "purpose": "work",
        "to": {"kind": "role", "role_id": role["role"]["id"]}});
    let given = by.mutation("task.dispatch", given, Uuid::now_v7()).await;
    ok(&given).clone()
}

/// The same with a role at rest, whose start the task has to wait for.
async fn gives(case: &Case, by: &mut Client, role: &Value) {
    let given = given(case, by, role).await;
    let queued = &given["queued_dispatch"]["state"];
    assert_eq!(queued, "queued", "{given}");
}

/// The state of the task's start, what it waits for and why it was refused.
fn queue(case: &Case) -> (String, Option<String>, Value) {
    let row = "SELECT state, reason, error FROM task_dispatch_queue";
    let (state, reason, error) = (case.core.db())
        .query_row(row, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, Option<String>>(2)?))
        })
        .unwrap();
    let error = error.map_or(Value::Null, |error| serde_json::from_str(&error).unwrap());
    (state, reason, error)
}

async fn resume_held_once(case: &Case, person: &mut Client, role: &Working) {
    let (state, reason, error) = queue(case);
    assert_eq!(state, "queued");
    assert_eq!(reason.as_deref(), Some("stopped_by_person"));
    assert_eq!(error, Value::Null);
    let db = case.core.db();
    let (task, assignment): (String, Option<String>) = db
        .query_row(
            "SELECT task_id, assignment_id FROM task_dispatch_queue",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(assignment.is_none());
    case.nobody_launched();

    let started = role.relaunch(person, 1, json!({"session":"resume"})).await;
    assert_eq!(ok(&started)["terminal"]["generation"], 2, "{started}");
    let launched = case.launched();
    assert_eq!(launched.session, role.launch.session);
    let delivered = launched
        .args
        .iter()
        .filter(|arg| arg.contains("Your task is") && arg.contains("Count the rows"))
        .count();
    assert_eq!(delivered, 1, "{:?}", launched.args);
    wait("the person's start admits the queued task", || {
        (queue(case).0 == "admitted").then_some(())
    })
    .await;
    let assigned: i64 = db
        .query_row(
            "SELECT count(*) FROM task_assignments WHERE task_id = ?1 AND purpose = 'work'",
            [&task],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(assigned, 1);
    let generations: Vec<i64> = db
        .prepare(
            "SELECT g.generation FROM assignment_generations g
         JOIN task_dispatch_queue q ON q.assignment_id = g.assignment_id WHERE q.task_id = ?1",
        )
        .unwrap()
        .query_map([&task], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(generations, [2]);
    case.nobody_launched();
}

/// An agent that gives a task, a role at rest on the plan's account, and what holds there by now.
async fn at_rest(client: AccountClient, config: &str, now_stands: Now) -> (Case, Client, Working) {
    let mut case = Case::configured(client, config).await;
    let lead = case.lead().await;
    let role = case.working().await;
    plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
    case.since_the_reading(&case.own, now_stands);
    (case, lead, role)
}

/// The role was not stopped, and nobody was started in its place.
fn still_at_rest(case: &Case, role: &Working) {
    case.nobody_launched();
    let works = terminal_generation(&case.core, role.terminal(), 1);
    assert!(works.is_some(), "the role was stopped");
}

/// Event: a lead gives its resting worker the next task. Under a plan or a subscription's token the
/// worker goes on with it after one question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_takes_a_resting_role_up_again_after_one_question() {
    for now_stands in [Now::Plan, Now::Token] {
        let (case, mut lead, role) = at_rest(AccountClient::ClaudeCode, "", now_stands).await;
        if now_stands == Now::Token {
            Names::Token.written(&case.core, &case.own);
        }
        let before = asked_who(&case.own);
        gives(&case, &mut lead, &role.started).await;
        let next = case.launched();
        let asked = asked_who(&case.own) - before;
        println!("{now_stands:?}: asked {asked}");
        assert_eq!(next.session, role.launch.session);
        assert_eq!(asked, 1);
    }
}

/// Event: the same, and the account was signed in with a key outside adehq since. The person is asked
/// once, while the worker still stands, and nobody asks the client again while they decide.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_asks_the_person_where_a_key_pays_by_now_before_the_role_is_stopped() {
    let (mut case, mut lead, role) = at_rest(AccountClient::ClaudeCode, "", Now::Key).await;
    let before = asked_who(&case.own);
    gives(&case, &mut lead, &role.started).await;
    wait("the question to the person", || {
        let (state, reason, error) = queue(&case);
        assert_eq!((state.as_str(), &error), ("queued", &Value::Null));
        (reason.as_deref() == Some("approval_pending")).then_some(())
    })
    .await;
    // Two more looks at the queue.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let args = json!({"project_id": case.project});
    let list = case.owner.req("control.approval.list", args).await;
    let cards = ok(&list)["approvals"].as_array().unwrap().clone();
    let cards: Vec<_> = (cards.iter())
        .filter(|card| card["op"] == "task.dispatch")
        .collect();
    println!("{cards:?}");
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["reasons"], json!(["api_account"]));
    still_at_rest(&case, &role);
    let asked = asked_who(&case.own) - before;
    assert_eq!(asked, 1);
}

/// Event: the same, and the person stops the worker while the task waits for their word. Then they
/// approve the task. That is their later word, so the worker starts for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_after_a_stop_starts_the_role_for_the_task() {
    for stops in [false, true] {
        let (mut case, mut lead, role) = at_rest(AccountClient::ClaudeCode, "", Now::Key).await;
        gives(&case, &mut lead, &role.started).await;
        wait("the question to the person", || {
            let (_, reason, error) = queue(&case);
            assert_eq!(error, Value::Null);
            (reason.as_deref() == Some("approval_pending")).then_some(())
        })
        .await;
        still_at_rest(&case, &role);
        if stops {
            let stop = stop(&role.started);
            ok(&case
                .owner
                .mutation("agent.stop", stop, Uuid::now_v7())
                .await);
            // Two more looks at the queue.
            tokio::time::sleep(Duration::from_millis(1_200)).await;
            case.nobody_launched();
        }
        let args = json!({"project_id": case.project});
        let list = case.owner.req("control.approval.list", args).await;
        let cards = ok(&list)["approvals"].as_array().unwrap();
        let card = cards.iter().find(|card| card["op"] == "task.dispatch");
        let yes = json!({"approval_id": card.unwrap()["id"], "decision": "approve"});
        ok(&case.owner.req("control.approval.decide", yes).await);

        let (state, error) = wait("the end of the task's start", || {
            let (state, _, error) = queue(&case);
            (state != "queued").then_some((state, error))
        })
        .await;
        println!("stopped {stops}: {state} {error}");
        assert_eq!(state, "admitted", "the approved task starts nobody");
        assert_eq!(case.launched().session, role.launch.session);
    }
}

/// Event: the same, and the client does not say who is signed in. The task waits through the tries
/// that the queue has, the worker stands, and then the one who gave the task hears the reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_waits_for_a_silent_client_and_is_given_back_with_the_reason() {
    let config = "recovery_retry_ms = 10\n";
    let (case, mut lead, role) = at_rest(AccountClient::ClaudeCode, config, Now::Silent).await;
    let before = asked_who(&case.own);
    gives(&case, &mut lead, &role.started).await;
    let error = wait("the end of the tries", || {
        let (state, _, error) = queue(&case);
        still_at_rest(&case, &role);
        (state != "queued").then_some((state, error))
    })
    .await;
    println!("{error:?}");
    assert_eq!(error.0, "refused");
    assert_eq!(error.1["details"]["reason"], "sign_in_unanswered");
    assert_eq!(error.1["details"]["account_id"], json!(case.own.id));
    assert_eq!(asked_who(&case.own) - before, 10);
}

/// Event: the same, and between two tries the person stops the worker. Then its client answers again,
/// which starts it for the task unless it was stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_in_the_pause_after_a_silent_client_wins_over_the_task() {
    for stops in [false, true] {
        let config = "recovery_retry_ms = 10\n";
        let (case, mut lead, role) = at_rest(AccountClient::ClaudeCode, config, Now::Silent).await;
        let mut person = case.core.owner().await;
        let gate = case.core.service().pty.park_choice();
        gives(&case, &mut lead, &role.started).await;
        assert!(gate.parks_within(BOUND), "no pause after the silent client");
        still_at_rest(&case, &role);
        if stops {
            let stopped = person.mutation("agent.stop", stop(&role.started), Uuid::now_v7());
            ok(&stopped.await);
        }
        *case.answer.lock().unwrap() = Some("claude.ai");
        gate.open();

        if !stops {
            assert_eq!(case.launched().session, role.launch.session);
            continue;
        }
        resume_held_once(&case, &mut person, &role).await;
    }
}

/// Event: the person gives the task themselves, and a key pays there by now. Their own word starts the
/// worker, and nobody is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_of_the_person_takes_the_role_up_again_and_asks_nobody_who_pays() {
    let (case, _lead, role) = at_rest(AccountClient::ClaudeCode, "", Now::Key).await;
    let before = asked_who(&case.own);
    let mut person = case.core.owner().await;
    gives(&case, &mut person, &role.started).await;
    assert_eq!(case.launched().session, role.launch.session);
    assert_eq!(asked_who(&case.own), before);
}

/// A task starts no role of another client: it is given, and whoever gave it hears that the agent will
/// not read it by itself.
fn waits_unread(case: &Case, given: &Value, resume: bool) {
    println!("{given}");
    assert!(given["queued_dispatch"].is_null(), "{given}");
    let unread = &given["unread_dispatch"];
    assert_eq!(unread["role"], "worker", "{given}");
    assert_eq!(unread["resume"], resume, "{given}");
    let queued = "SELECT count(*) FROM task_dispatch_queue";
    let queued = (case.core.db()).query_row(queued, [], |row| row.get::<_, i64>(0));
    assert_eq!(queued.unwrap(), 0);
}

/// Event: the resting worker is one of Codex. Only Claude Code proves that its agent stands, so the
/// task starts nobody here, whoever pays, and the start that its giver asks for then asks who pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_to_a_resting_role_of_codex_starts_nobody() {
    for now_stands in [Now::Key, Now::Silent, Now::Plan] {
        let (case, mut lead, role) = at_rest(AccountClient::Codex, "", now_stands).await;
        let given = given(&case, &mut lead, &role.started).await;
        waits_unread(&case, &given, true);
        // Time for the start that would follow.
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        still_at_rest(&case, &role);
    }
}

/// Event: the same with Antigravity, which can never say who pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_to_a_resting_role_whose_client_never_says_who_pays_starts_nobody() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    let (account, _, launches) =
        super::super::super::failed_answers::agy(&case.core, &mut case.owner).await;
    let both = [(&case.own, None), (&account, None)];
    plan(&case.core, &case.project, &both, &[], false);
    let mut person = case.core.owner().await;
    let started = case.names(&mut person, "worker", &account).await;
    let started = ok(&started).clone();
    launches.recv_timeout(BOUND).unwrap();
    let session = Uuid::now_v7().to_string();
    let service = case.core.service();
    for (event, more) in [
        ("SessionStart", json!({})),
        ("PreInvocation", json!({})),
        (
            "Stop",
            json!({"terminationReason": "NO_TOOL_CALL", "error": "", "fullyIdle": true}),
        ),
    ] {
        let mut payload = more;
        payload["conversationId"] = json!(session);
        payload["rootConversationId"] = json!(session);
        let report = json!({"terminal_id": started["terminal"]["id"], "generation": 1,
            "source": "antigravity_hook", "event": event,
            "payload_bytes": payload.to_string().len(), "payload": payload, "truncated": false});
        let report = serde_json::from_value(report).unwrap();
        let outcome = service.pty.adapter_report(&service, &report, None);
        let accepted = matches!(outcome, crate::agents::ReportOutcome::Accepted);
        assert!(accepted, "{event}");
    }
    let given = given(&case, &mut lead, &started).await;
    waits_unread(&case, &given, false);
    let next = launches.recv_timeout(Duration::from_millis(1_200));
    assert!(next.is_err(), "the worker was started again");
}

/// Event: a lead gives its resting worker a task, and the worker gets another title while its client
/// is asked who pays. The queue looks again and starts it, unless the person stops it before that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_queue_looks_again_wins_over_the_task() {
    for stops in [false, true] {
        let (case, mut lead, role) = at_rest(AccountClient::ClaudeCode, "", Now::Plan).await;
        let mut person = case.core.owner().await;
        *case.answer.lock().unwrap() = Some(HELD);
        let before = asked_who(&case.own);
        gives(&case, &mut lead, &role.started).await;
        wait("the question to the client", || {
            (asked_who(&case.own) > before).then_some(())
        })
        .await;
        let gate = case.core.service().pty.park_choice();
        let title = "UPDATE roles SET title = 'renamed' WHERE id = ?1";
        let id = role.started["role"]["id"].as_str();
        assert_eq!(case.core.db().execute(title, [id]).unwrap(), 1);
        *case.answer.lock().unwrap() = Some("claude.ai");
        assert!(gate.parks_within(BOUND), "the queue does not look again");
        if stops {
            let stopped = person.mutation("agent.stop", stop(&role.started), Uuid::now_v7());
            ok(&stopped.await);
        }
        gate.open();

        if !stops {
            assert_eq!(case.launched().session, role.launch.session);
            continue;
        }
        resume_held_once(&case, &mut person, &role).await;
    }
}
