//! The person closes adehq with a stop of all agents and opens it again, as at every update
//! (docs/contracts/core-ipc.md 4.10). Meanwhile the account can have been signed in with a key outside
//! adehq, and nobody presses anything for the agents that come back.
use super::*;

/// How long an agent may stay down once its client answers again.
const COMES_BACK: Duration = Duration::from_secs(30);

/// An agent whose session was over with its turn when the person closed adehq.
struct Resting {
    started: Value,
    session: String,
    /// The session of Claude Code is used for as long as this stays.
    _peer: Option<Client>,
}

impl Resting {
    async fn new(case: &Case, key: &str, account: &Account) -> Self {
        let core = &case.core;
        let mut owner = core.owner().await;
        let (started, launch, peer) = if account.client == AccountClient::ClaudeCode {
            let (started, launch) = core
                .launch(&mut owner, &case.project, &account.id, key, "worker")
                .await;
            let terminal = &started["terminal"];
            let mut peer = verified_claude(core, terminal, &launch, false).await;
            idle(core, &mut peer, terminal, &launch).await;
            (started, launch, Some(peer))
        } else {
            let started = ok(&case.names(&mut owner, key, account).await).clone();
            let launch = case.launched();
            write_codex_rollout(account, &launch);
            prove_codex(core, &started["terminal"], &launch, false).await;
            codex_notify(&mut owner, &started["terminal"], &launch.session).await;
            (started, launch, None)
        };
        wait("the session that can be resumed", || {
            let binding = &adapter(core, &started["terminal"])?["binding"];
            (binding["session"]["resumable"] == true).then_some(())
        })
        .await;
        Self {
            started,
            session: launch.session,
            _peer: peer,
        }
    }

    /// Its line in the summary of the opening, once there is one.
    async fn line(&self, core: &Core) -> String {
        let mut owner = core.owner().await;
        tokio::time::timeout(COMES_BACK, async {
            loop {
                if let Some(state) = self.shown(&mut owner).await {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the summary tells what became of the agent")
    }

    async fn shown(&self, owner: &mut Client) -> Option<String> {
        let status = owner.req("core.status", json!({})).await;
        let lines = ok(&status)["restore_summary"].as_array()?.clone();
        let own = |line: &&Value| line["role_id"] == self.started["role"]["id"];
        let line = lines.iter().find(own)?;
        Some(line["state"].as_str().unwrap().to_owned())
    }
}

impl Case {
    /// Both accounts belong to the project, and the plan moves nobody.
    async fn of_a_window(client: AccountClient) -> Self {
        let case = Self::new(client).await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        case.core.service().pty.test_queue_turn_gates();
        case
    }

    /// The window has to stay until the core has stopped: one that goes away cancels its close.
    #[must_use]
    async fn closes(&self) -> Client {
        let mut window = self.core.owner().await;
        let closed = window
            .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
            .await;
        assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
        window
    }

    /// The sessions that go on, in one new process each, and nobody besides them.
    async fn come_back(&self, agents: &[&Resting]) {
        let mut due: Vec<_> = agents.iter().map(|agent| agent.session.clone()).collect();
        let until = Instant::now() + COMES_BACK;
        while !due.is_empty() {
            assert!(Instant::now() < until, "these agents stay down: {due:?}");
            let launched = match self.own.client {
                AccountClient::Codex => self.codex.try_recv(),
                _ => self.core.launches.try_recv(),
            };
            let Ok(launch) = launched else {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            let own = due.iter().position(|session| *session == launch.session);
            due.remove(own.unwrap_or_else(|| panic!("nobody waits for {}", launch.session)));
        }
        self.nobody_launched();
    }
}

/// Event: an update of adehq, with two agents on one account. A session goes on where the plan pays,
/// also with the token of the subscription. Where a key pays by now nobody starts, and the client was
/// asked once for the two of them.
async fn go_on_where_the_plan_pays(client: AccountClient) {
    let mut stand = events(client).to_vec();
    stand.retain(|now_stands| *now_stands != Now::Silent);
    if stand.contains(&Now::Key) && client == AccountClient::ClaudeCode {
        stand.push(Now::Token);
    }
    let mut wrong = Vec::new();
    for now_stands in stand {
        let mut case = Case::of_a_window(client).await;
        let first = Resting::new(&case, "first", &case.own).await;
        let second = Resting::new(&case, "second", &case.own).await;
        let _window = case.closes().await;
        case.since_the_reading(&case.own, now_stands);
        let before = questions(&case.own);
        case.core.restart();
        if matches!(now_stands, Now::Plan | Now::Token) {
            case.come_back(&[&first, &second]).await;
        }
        let lines = [first.line(&case.core).await, second.line(&case.core).await];
        let asked = questions(&case.own) - before;
        println!("{client:?}, {now_stands:?}: {lines:?}, asked {asked}");
        let goes_on = matches!(now_stands, Now::Plan | Now::Token);
        let due = if goes_on { "continued" } else { "unavailable" };
        if lines != [due, due] {
            wrong.push(format!("{now_stands:?}: {lines:?}"));
        } else if !goes_on {
            case.nobody_launched();
        }
        // The settings of the project name their key without the client.
        if now_stands == Now::Key && asked != 1 {
            wrong.push(format!("{asked} questions for one account"));
        }
    }
    assert!(wrong.is_empty(), "{client:?}: {wrong:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_claude() {
    go_on_where_the_plan_pays(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_codex() {
    go_on_where_the_plan_pays(AccountClient::Codex).await;
}

/// Event: one of two accounts was signed in with a key. The agent on the other one goes on.
async fn one_of_two_accounts_has_a_key(client: AccountClient) {
    if !events(client).contains(&Now::Key) {
        return;
    }
    let mut case = Case::of_a_window(client).await;
    let keyed = Resting::new(&case, "keyed", &case.own).await;
    let free = Resting::new(&case, "free", &case.other).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Key);
    if client == AccountClient::ClaudeCode {
        fs::write(case.other.home.join(CLAUDE_SIGNED_IN_WITH), "claude.ai").unwrap();
    }
    case.core.restart();
    case.come_back(&[&free]).await;
    let lines = [keyed.line(&case.core).await, free.line(&case.core).await];
    println!("{client:?}: {lines:?}");
    assert_eq!(lines, ["unavailable", "continued"], "{client:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_in_one_account_keeps_no_agent_of_another_one_down_claude() {
    one_of_two_accounts_has_a_key(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_in_one_account_keeps_no_agent_of_another_one_down_codex() {
    one_of_two_accounts_has_a_key(AccountClient::Codex).await;
}

/// Event: the computer has no network yet when adehq opens, so the client says nothing. The window
/// opens all the same, the agents are not given up, and what the client says later decides.
async fn wait_for_a_silent_client(client: AccountClient) {
    if !events(client).contains(&Now::Silent) {
        return;
    }
    for later in [Now::Plan, Now::Key] {
        let mut case = Case::of_a_window(client).await;
        let first = Resting::new(&case, "first", &case.own).await;
        let second = Resting::new(&case, "second", &case.own).await;
        let _window = case.closes().await;
        case.since_the_reading(&case.own, Now::Silent);
        let before = questions(&case.own);
        case.core.restart();
        // It opens before the client has said anything.
        let mut owner = case.core.owner().await;
        wait("the question to the silent client", || {
            (questions(&case.own) > before).then_some(())
        })
        .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        case.nobody_launched();
        for agent in [&first, &second] {
            let given_up = agent.shown(&mut owner).await;
            assert_ne!(given_up.as_deref(), Some("unavailable"), "{client:?}");
        }

        let (by_plan, keys) = methods(client);
        if later == Now::Plan {
            *case.answer.lock().unwrap() = Some(by_plan);
            case.come_back(&[&first, &second]).await;
        } else {
            fs::write(case.own.home.join(SIGNED_IN_WITH), keys[0]).unwrap();
            *case.answer.lock().unwrap() = Some(keys[0]);
        }
        let lines = [first.line(&case.core).await, second.line(&case.core).await];
        println!("{client:?}, then {later:?}: {lines:?}");
        let expected = if later == Now::Plan {
            "continued"
        } else {
            "unavailable"
        };
        assert_eq!(lines, [expected, expected], "{client:?}");
        case.nobody_launched();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_wait_for_a_client_that_gives_no_answer_yet_claude() {
    wait_for_a_silent_client(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_wait_for_a_client_that_gives_no_answer_yet_codex() {
    wait_for_a_silent_client(AccountClient::Codex).await;
}

/// Event: the client is still silent, and the person starts one of the two agents by hand. Once the
/// client answers, only the other one is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_person_starts_meanwhile_is_not_started_again() {
    let client = AccountClient::ClaudeCode;
    if !events(client).contains(&Now::Silent) {
        return;
    }
    let mut case = Case::of_a_window(client).await;
    let pressed = Resting::new(&case, "pressed", &case.own).await;
    let waits = Resting::new(&case, "waits", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Silent);
    case.core.restart();
    let mut owner = case.core.owner().await;
    // adehq starts nobody while the client is silent, so the press finds the agent stopped.
    tokio::time::sleep(Duration::from_secs(1)).await;
    case.nobody_launched();
    let press = json!({"role_id": pressed.started["role"]["id"], "expect_generation": 1,
        "grace_ms": 0, "session": "resume"});
    let answer = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    println!("the person's press: {answer}");
    ok(&answer);
    case.come_back(&[&pressed]).await;
    *case.answer.lock().unwrap() = Some(methods(client).0);
    case.come_back(&[&waits]).await;
    assert_eq!(waits.line(&case.core).await, "continued");
    case.nobody_launched();
}

/// Event: the client is still silent, and the person closes adehq again. The agents come back at the
/// opening after that.
async fn are_closed_again_while_they_wait(client: AccountClient) {
    if !events(client).contains(&Now::Silent) {
        return;
    }
    let mut case = Case::of_a_window(client).await;
    let first = Resting::new(&case, "first", &case.own).await;
    let second = Resting::new(&case, "second", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Silent);
    case.core.restart();
    drop(case.core.owner().await);
    case.nobody_launched();
    let _again = case.closes().await;
    case.nobody_launched();
    *case.answer.lock().unwrap() = Some(methods(client).0);
    case.core.restart();
    case.come_back(&[&first, &second]).await;
    println!("{client:?}: both are back after the second opening");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_close_while_the_agents_wait_loses_none_of_them_claude() {
    are_closed_again_while_they_wait(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_close_while_the_agents_wait_loses_none_of_them_codex() {
    are_closed_again_while_they_wait(AccountClient::Codex).await;
}

/// Event: adehq was closed for the night, so the numbers of the account are ten hours old.
async fn comes_back_after_a_night(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    (case.own).reading_at(&case.core, 20, now() - 6 * HOUR, now() - 10 * HOUR);
    case.core.restart();
    let line = agent.line(&case.core).await;
    println!("{client:?}, after a night: {line}");
    assert_eq!(line, "continued", "{client:?}");
    case.come_back(&[&agent]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_comes_back_after_a_night_claude() {
    comes_back_after_a_night(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_comes_back_after_a_night_codex() {
    comes_back_after_a_night(AccountClient::Codex).await;
}

/// Event: the person has said that this account is paid by use, and works on it. Nothing about who
/// pays has changed at the opening, so the agent goes on as before.
async fn goes_on_where_the_person_pays(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "paid", &case.own).await;
    let _window = case.closes().await;
    stands(
        &case.core,
        &case.own,
        ("api_key", "none", Some(methods(client).1[0])),
    );
    case.core.restart();
    case.come_back(&[&agent]).await;
    assert_eq!(agent.line(&case.core).await, "continued", "{client:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_on_an_account_that_the_person_pays_for_goes_on_claude() {
    goes_on_where_the_person_pays(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_on_an_account_that_the_person_pays_for_goes_on_codex() {
    goes_on_where_the_person_pays(AccountClient::Codex).await;
}
