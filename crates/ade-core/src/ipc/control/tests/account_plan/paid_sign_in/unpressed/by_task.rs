//! A task that is given to a role at rest takes its session up again (docs/contracts/tasks.md 2.2). That
//! is a start like the others, so who pays there is asked before it (docs/contracts/accounts.md 4.4).
use super::*;

/// `by` gives the resting role a task, which has to wait for the role's start.
async fn gives(case: &Case, by: &mut Client, role: &Value) {
    let task = json!({"project_id": case.project, "kind": "research", "title": "Count the rows"});
    let created = by.mutation("task.create", task, Uuid::now_v7()).await;
    let given = json!({"task_id": ok(&created)["task"]["id"], "purpose": "work",
        "to": {"kind": "role", "role_id": role["role"]["id"]}});
    let given = by.mutation("task.dispatch", given, Uuid::now_v7()).await;
    let queued = &ok(&given)["queued_dispatch"]["state"];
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
    use AccountClient::{ClaudeCode, Codex};
    for (client, now_stands) in [
        (ClaudeCode, Now::Plan),
        (ClaudeCode, Now::Token),
        (Codex, Now::Plan),
    ] {
        let (case, mut lead, role) = at_rest(client, "", now_stands).await;
        let before = asked_who(&case.own);
        gives(&case, &mut lead, &role.started).await;
        let next = case.launched();
        let asked = asked_who(&case.own) - before;
        println!("{client:?}, {now_stands:?}: asked {asked}");
        assert_eq!(next.session, role.launch.session);
        // Only the stand-in for Claude Code counts the questions.
        assert_eq!(asked, usize::from(client == ClaudeCode));
    }
}

/// Event: the same, and the account was signed in with a key outside adehq since. The person is asked
/// once, while the worker still stands, and nobody asks the client again while they decide.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_asks_the_person_where_a_key_pays_by_now_before_the_role_is_stopped() {
    for client in CLIENTS {
        let (mut case, mut lead, role) = at_rest(client, "", Now::Key).await;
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
        println!("{client:?}: {cards:?}");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["reasons"], json!(["api_account"]));
        still_at_rest(&case, &role);
        let asked = asked_who(&case.own) - before;
        assert_eq!(asked, usize::from(client == AccountClient::ClaudeCode));
    }
}

/// Event: the same, and the client does not say who is signed in. The task waits through the tries
/// that the queue has, the worker stands, and then the one who gave the task hears the reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_waits_for_a_silent_client_and_is_given_back_with_the_reason() {
    for client in CLIENTS {
        let config = "recovery_retry_ms = 10\n";
        let (case, mut lead, role) = at_rest(client, config, Now::Silent).await;
        let before = asked_who(&case.own);
        gives(&case, &mut lead, &role.started).await;
        let error = wait("the end of the tries", || {
            let (state, _, error) = queue(&case);
            still_at_rest(&case, &role);
            (state != "queued").then_some((state, error))
        })
        .await;
        println!("{client:?}: {error:?}");
        assert_eq!(error.0, "refused");
        assert_eq!(error.1["details"]["reason"], "sign_in_unanswered");
        assert_eq!(error.1["details"]["account_id"], json!(case.own.id));
        if client == AccountClient::ClaudeCode {
            assert_eq!(asked_who(&case.own) - before, 10);
        }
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

/// Event: the resting worker is one of Antigravity, which can never say who pays. The kind that the
/// person gave the account counts, and the task starts the worker as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_starts_a_resting_role_whose_client_never_says_who_pays_as_before() {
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
    gives(&case, &mut lead, &started).await;
    launches.recv_timeout(BOUND).expect("the worker went on");
    let (state, reason, error) = queue(&case);
    println!("{state}, {reason:?}, {error}");
    assert_eq!(reason, None);
    assert_eq!(error, Value::Null);
}
