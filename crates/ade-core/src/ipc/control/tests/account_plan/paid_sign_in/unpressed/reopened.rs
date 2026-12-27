//! The person closes adehq with a stop of all agents and opens it again, as at every update
//! (docs/contracts/core-ipc.md 4.10). Meanwhile the account can have been signed in with a key outside
//! adehq, and nobody presses anything for the agents that come back.
use super::*;

mod last_look;
mod pressed;

/// What the row says of an agent whose client has not said yet who pays.
const WAITS: [&str; 2] = ["checking_payer", "payer_silent"];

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
        Self::in_project(case, &case.project, key, account).await
    }

    /// Codex starts in the case's own project only.
    async fn in_project(case: &Case, project: &str, key: &str, account: &Account) -> Self {
        let core = &case.core;
        let mut owner = core.owner().await;
        let (started, launch, peer) = if account.client == AccountClient::ClaudeCode {
            let (started, launch) = core
                .launch(&mut owner, project, &account.id, key, "worker")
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

    /// Its line in the summary of the opening, once it is known who pays.
    async fn line(&self, core: &Core) -> String {
        let mut owner = core.owner().await;
        tokio::time::timeout(COMES_BACK, async {
            loop {
                let state = self.shown(&mut owner).await;
                if let Some(state) = state.filter(|state| !WAITS.contains(&state.as_str())) {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the summary tells what became of the agent")
    }

    /// Its row goes once the person has started it, whatever the client does.
    async fn waits_no_more(&self, owner: &mut Client) {
        let gone = async {
            while self.shown(owner).await.is_some() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let gone = tokio::time::timeout(Duration::from_secs(5), gone).await;
        gone.expect("the row still waits for the client");
    }

    async fn is_shown_as(&self, owner: &mut Client, state: &str) {
        let told = tokio::time::timeout(Duration::from_secs(5), async {
            while self.shown(owner).await.as_deref() != Some(state) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        let told = told.await;
        told.unwrap_or_else(|_| panic!("the row never says {state}"));
    }

    async fn shown(&self, owner: &mut Client) -> Option<String> {
        let line = self.row(owner).await?;
        Some(line["state"].as_str().unwrap().to_owned())
    }

    async fn row(&self, owner: &mut Client) -> Option<Value> {
        let status = owner.req("core.status", json!({})).await;
        let lines = ok(&status)["restore_summary"].as_array()?.clone();
        let own = |line: &Value| line["role_id"] == self.started["role"]["id"];
        lines.into_iter().find(own)
    }

    /// Two minutes have passed since the opening, and the row says that the client is silent.
    async fn is_silent(&self, case: &Case, owner: &mut Client) {
        case.core.service().age_reopened(2 * MINUTE);
        self.is_shown_as(owner, WAITS[1]).await;
    }

    /// The person continues the session by hand and names the account. `seen`: what the row said of who
    /// pays.
    async fn is_pressed(
        &self,
        case: &Case,
        account: &Account,
        seen: Option<&str>,
    ) -> tokio::task::JoinHandle<Value> {
        self.is_pressed_within(case, account, seen, BOUND).await
    }

    /// `bound`: how long its answer may take.
    async fn is_pressed_within(
        &self,
        case: &Case,
        account: &Account,
        seen: Option<&str>,
        bound: Duration,
    ) -> tokio::task::JoinHandle<Value> {
        let mut press = json!({"role_id": self.started["role"]["id"], "expect_generation": 1,
            "grace_ms": 0, "session": "resume", "account_id": account.id});
        if let Some(seen) = seen {
            press["payer_seen"] = json!(seen);
        }
        let mut owner = case.core.owner().await;
        tokio::spawn(async move {
            let id = Some(Uuid::now_v7());
            owner.call_within("agent.relaunch", press, id, bound).await
        })
    }

    /// Nobody has started the agent, since nothing says how much of its limits is left. The person
    /// does, and the same session goes on once.
    async fn goes_on_by_hand(&self, case: &Case, owner: &mut Client) {
        case.nobody_launched();
        let pressed = self.is_pressed(case, &case.own, None).await;
        case.come_back(&[self]).await;
        ok(&pressed.await.unwrap());
        self.waits_no_more(owner).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();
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

    /// The desktop's notices of the opened adehq, in English.
    fn hears_notices(&self) -> Arc<Service> {
        let service = self.core.service();
        let state = service.platform.paths.dirs().state.clone();
        fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
        service.notifications.test_capture(&service);
        service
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
        if !goes_on {
            let row = first.row(&mut case.core.owner().await).await;
            let reason = row.map_or(Value::Null, |row| row["reason"].clone());
            if reason != "key" {
                wrong.push(format!("{now_stands:?}, the reason: {reason}"));
            }
        }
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

/// Event: two agents share an account, and the settings of one project have named a key meanwhile. The
/// client is asked once for both, and its answer lets nobody go on where the key pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_in_one_project_holds_only_the_agents_of_that_project() {
    let mut case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let quiet = case.core.project("quiet");
    plan(&case.core, &quiet, &[(&case.own, None)], &[], false);
    let free = Resting::in_project(&case, &quiet, "free", &case.own).await;
    let keyed = Resting::new(&case, "keyed", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::ProjectKey);
    case.core.restart();
    case.come_back(&[&free]).await;
    let lines = [free.line(&case.core).await, keyed.line(&case.core).await];
    println!("one account, a key in one project: {lines:?}");
    assert_eq!(lines, ["continued", "unavailable"]);
    case.nobody_launched();
}

/// Event: the computer has no network yet when adehq opens, so the client says nothing. The window
/// opens all the same, the agents are not given up, and what the client says later decides.
async fn wait_for_a_silent_client(client: AccountClient) {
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
            let row = agent.shown(&mut owner).await;
            assert_eq!(row.as_deref(), Some("checking_payer"), "{client:?}");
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
    pressed.is_silent(&case, &mut owner).await;
    let press = json!({"role_id": pressed.started["role"]["id"], "expect_generation": 1,
        "grace_ms": 0, "session": "resume", "payer_seen": "silent"});
    let answer = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    println!("the person's press: {answer}");
    ok(&answer);
    case.come_back(&[&pressed]).await;
    pressed.waits_no_more(&mut owner).await;
    *case.answer.lock().unwrap() = Some(methods(client).0);
    case.come_back(&[&waits]).await;
    assert_eq!(waits.line(&case.core).await, "continued");
    case.nobody_launched();
}

/// Event: the client is still silent, and the person closes adehq again. The agents come back at the
/// opening after that.
async fn are_closed_again_while_they_wait(client: AccountClient) {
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

/// Event: adehq is opened again. The plan pays on both accounts, and the client of the first one gives no
/// numbers of its limits: nobody asks Claude Code for them in a folder with an organisation's settings,
/// and this Codex ends before it says any. The session of the agent on the other account is gone. Both
/// stay down, each with its own reason, and the person can start the first one.
async fn stand_for_their_own_reasons(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let whole = Resting::new(&case, "whole", &case.own).await;
    let gone = Resting::new(&case, "gone", &case.other).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    case.since_the_reading(&case.other, Now::Plan);
    let unread = |case: &Case| {
        let unread = "DELETE FROM account_readings WHERE account_id = ?1";
        case.core.db().execute(unread, [&case.own.id]).unwrap()
    };
    assert_eq!(unread(&case), 1);
    let gives_none = case.own.home.join(match client {
        AccountClient::Codex => TELLS_NO_LIMITS,
        _ => "remote-settings.json",
    });
    fs::write(&gives_none, "{}").unwrap();
    let sessions = match client {
        AccountClient::Codex => "sessions",
        _ => "projects",
    };
    fs::remove_dir_all(case.other.home.join(sessions)).unwrap();
    case.core.restart();

    let mut owner = case.core.owner().await;
    let mut reasons = Vec::new();
    for (agent, name) in [(&whole, "whole"), (&gone, "gone")] {
        let line = agent.line(&case.core).await;
        assert_eq!(line, "unavailable", "{client:?}, {name}");
        let row = agent.row(&mut owner).await.expect("its row");
        reasons.push(row["reason"].clone());
    }
    assert_eq!(
        reasons,
        [json!("limits_unknown"), Value::Null],
        "{client:?}"
    );
    if client == AccountClient::Codex {
        // It can be asked, so the press asks it once more, and by then it tells them.
        fs::remove_file(gives_none).unwrap();
        unread(&case);
    }
    whole.goes_on_by_hand(&case, &mut owner).await;
    let left = gone.shown(&mut owner).await;
    assert_eq!(left.as_deref(), Some("unavailable"), "{client:?}, gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_limits_and_a_lost_session_have_their_own_rows_claude() {
    stand_for_their_own_reasons(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_limits_and_a_lost_session_have_their_own_rows_codex() {
    stand_for_their_own_reasons(AccountClient::Codex).await;
}

/// Event: the client says that nobody is signed in to the account when adehq is opened again. The rows
/// say so and nobody starts. The person signs in, and the same sessions go on, once each: one by the
/// person's press before adehq has asked again, and the other by adehq once that press has heard the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_without_a_sign_in_go_on_once_the_person_has_signed_in() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let pressed = Resting::new(&case, "pressed", &case.own).await;
    let waits = Resting::new(&case, "waits", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let says = case.own.home.join(CLAUDE_SIGNED_IN_WITH);
    fs::write(&says, NAMES_NOBODY).unwrap();
    case.core.restart();
    let service = case.hears_notices();
    let mut owner = case.core.owner().await;
    for agent in [&pressed, &waits] {
        assert_eq!(agent.line(&case.core).await, "unavailable");
        let row = agent.row(&mut owner).await.unwrap();
        assert_eq!(row["reason"], "signed_out", "{row}");
    }
    let shown = || service.notifications.test_shown();
    wait("the notice", || (!shown().is_empty()).then_some(())).await;
    // It is asked twice more, and the rows stay: the last question begins only after the outcome of the
    // one before is stored.
    for _ in 0..2 {
        let ended = service.payer_answers(&case.own.id);
        service.age_reopened(2 * MINUTE);
        wait("the end of the next question", || {
            (service.payer_answers(&case.own.id) > ended).then_some(())
        })
        .await;
    }
    let row = waits.row(&mut owner).await.unwrap();
    assert_eq!(row["reason"], "signed_out", "{row}");
    case.nobody_launched();

    fs::write(&says, methods(client).0).unwrap();
    let press = pressed.is_pressed(&case, &case.own, None).await;
    case.come_back(&[&pressed, &waits]).await;
    ok(&press.await.unwrap());
    pressed.waits_no_more(&mut owner).await;
    // Until the outcome of adehq's own start is stored, the row says what it said before.
    waits.is_shown_as(&mut owner, "continued").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    case.nobody_launched();
    assert_eq!(shown().len(), 1, "{:?}", shown());
}

async fn dismissed(owner: &mut Client) {
    let answer = owner.req("core.dismiss_restore_summary", json!({})).await;
    ok(&answer);
}

/// How long the core took from its start to Ready, by its own clock.
async fn opening(core: &Core) -> i64 {
    let status = core.owner().await.req("core.status", json!({})).await;
    let seen = now();
    let started = ok(&status)["core"]["started_at"].as_str().unwrap();
    seen - crate::wire::accounts::parse_limit_timestamp(started).unwrap()
}

/// An opening that waited for a client that hangs would take at least this long.
const WAITED_MS: i64 = 5_000;

/// Event: the clients of two accounts hang while adehq opens, and answer after half a minute. The
/// window is open meanwhile and says that adehq checks who pays. Then the agent on the plan comes
/// back by itself, and the one whose account pays by a key by now does not.
async fn two_clients_hang(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let keyed = Resting::new(&case, "keyed", &case.own).await;
    let free = Resting::new(&case, "free", &case.other).await;
    let _window = case.closes().await;
    for account in [&case.own, &case.other] {
        case.since_the_reading(account, Now::Plan);
        fs::write(account.home.join(HANGS), "").unwrap();
    }
    let before = [questions(&case.own), questions(&case.other)];
    case.core.restart();
    let took = opening(&case.core).await;
    println!("{client:?}, two clients hang: open after {took} ms");
    let hung = Instant::now();
    let mut owner = case.core.owner().await;
    for agent in [&keyed, &free] {
        let row = agent.shown(&mut owner).await;
        assert_eq!(row.as_deref(), Some("checking_payer"), "{client:?}");
    }
    assert!(took < WAITED_MS, "the window waited: {took} ms");
    // Both are asked at once, not one after the other.
    wait("the questions to both clients", || {
        (questions(&case.own) > before[0] && questions(&case.other) > before[1]).then_some(())
    })
    .await;
    assert!(hung.elapsed() < COMES_BACK / 3, "one after the other");
    tokio::time::sleep(COMES_BACK.saturating_sub(hung.elapsed())).await;
    case.nobody_launched();

    let signed_in_with = match client {
        AccountClient::ClaudeCode => CLAUDE_SIGNED_IN_WITH,
        _ => SIGNED_IN_WITH,
    };
    fs::write(case.own.home.join(signed_in_with), methods(client).1[0]).unwrap();
    for account in [&case.own, &case.other] {
        fs::remove_file(account.home.join(HANGS)).unwrap();
    }
    case.come_back(&[&free]).await;
    let lines = [keyed.line(&case.core).await, free.line(&case.core).await];
    println!("{client:?}, then they answer: {lines:?}");
    assert_eq!(lines, ["unavailable", "continued"], "{client:?}");
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_clients_that_hang_hold_no_window_claude() {
    two_clients_hang(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_clients_that_hang_hold_no_window_codex() {
    two_clients_hang(AccountClient::Codex).await;
}

/// Event: the client would hang, and adehq opens with no agent to bring back, or with one on an
/// account that the person pays for. Nobody is asked, and the window waits for nothing.
async fn opens_at_once_without_a_question(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    fs::write(case.own.home.join(HANGS), "").unwrap();
    let before = questions(&case.own);
    case.core.restart();
    let nobody = opening(&case.core).await;
    assert_eq!(questions(&case.own), before, "{client:?}, with nobody");
    fs::remove_file(case.own.home.join(HANGS)).unwrap();

    let agent = Resting::new(&case, "paid", &case.own).await;
    let _window = case.closes().await;
    let by_key = ("api_key", "none", Some(methods(client).1[0]));
    stands(&case.core, &case.own, by_key);
    fs::write(case.own.home.join(HANGS), "").unwrap();
    let before = questions(&case.own);
    case.core.restart();
    let paid = opening(&case.core).await;
    println!("{client:?}: open after {nobody} ms with nobody, {paid} ms with a paid account");
    assert!(nobody < WAITED_MS && paid < WAITED_MS);
    assert_eq!(
        questions(&case.own),
        before,
        "{client:?}, with a paid account"
    );
    case.come_back(&[&agent]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_waits_for_nothing_where_nobody_is_asked_claude() {
    opens_at_once_without_a_question(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_waits_for_nothing_where_nobody_is_asked_codex() {
    opens_at_once_without_a_question(AccountClient::Codex).await;
}

/// Event: the client says nothing for more than two minutes. The person reads that it is silent, and
/// adehq asks on: the network comes back later, and so does the agent.
async fn is_silent_for_long(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Silent);
    case.core.restart();
    let service = case.hears_notices();
    let mut owner = case.core.owner().await;
    assert_eq!(agent.shown(&mut owner).await.as_deref(), Some(WAITS[0]));
    service.age_reopened(2 * MINUTE);
    agent.is_shown_as(&mut owner, WAITS[1]).await;
    case.nobody_launched();
    let shown = || service.notifications.test_shown();
    wait("the notice", || (!shown().is_empty()).then_some(())).await;
    *case.answer.lock().unwrap() = Some(methods(client).0);
    service.age_reopened(2 * MINUTE);
    case.come_back(&[&agent]).await;
    assert_eq!(agent.line(&case.core).await, "continued", "{client:?}");
    // The person was told once, and the row shows the rest.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let notices = shown();
    println!("{client:?}, silent for long, the notices: {notices:?}");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("did not say who pays"), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_is_silent_for_long_is_named_and_asked_on_claude() {
    is_silent_for_long(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_is_silent_for_long_is_named_and_asked_on_codex() {
    is_silent_for_long(AccountClient::Codex).await;
}

/// Event: the person dismisses the summary while it still says that adehq checks who pays, and the
/// client stays silent. The row comes back once, with the reason, and not after another dismissal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dismissed_row_comes_back_once_when_its_client_stays_silent() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Silent);
    case.core.restart();
    let service = case.hears_notices();
    let mut owner = case.core.owner().await;
    assert_eq!(agent.shown(&mut owner).await.as_deref(), Some(WAITS[0]));
    dismissed(&mut owner).await;
    // Nothing brings the row back before the two minutes are over.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(agent.shown(&mut owner).await, None);
    service.age_reopened(2 * MINUTE);
    agent.is_shown_as(&mut owner, WAITS[1]).await;
    let shown = || service.notifications.test_shown();
    wait("the notice", || (!shown().is_empty()).then_some(())).await;
    dismissed(&mut owner).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(agent.shown(&mut owner).await, None, "the person knows it");
    let notices = shown();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("did not say who pays"), "{notices:?}");
    case.nobody_launched();
}

/// Event: the person dismisses the summary while two agents wait. One comes back, which begins a new
/// summary, and the client of the other one stays silent: its row says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outcome_after_a_dismissal_loses_no_agent_that_still_waits() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let held = Resting::new(&case, "held", &case.own).await;
    let free = Resting::new(&case, "free", &case.other).await;
    let _window = case.closes().await;
    for account in [&case.own, &case.other] {
        case.since_the_reading(account, Now::Plan);
        fs::write(account.home.join(HANGS), "").unwrap();
    }
    case.core.restart();
    let mut owner = case.core.owner().await;
    dismissed(&mut owner).await;
    for agent in [&held, &free] {
        assert_eq!(agent.shown(&mut owner).await, None);
    }
    fs::remove_file(case.other.home.join(HANGS)).unwrap();
    case.come_back(&[&free]).await;
    assert_eq!(free.line(&case.core).await, "continued");
    case.core.service().age_reopened(2 * MINUTE);
    held.is_shown_as(&mut owner, WAITS[1]).await;
    assert_eq!(free.shown(&mut owner).await.as_deref(), Some("continued"));
    case.nobody_launched();
    // All is asserted. The client beside an introduced one is not cut off there, and would hold the end.
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        let _ = fs::remove_file(case.own.home.join(HANGS));
    }
}

/// Event: one of two agents is back at once, and the client of the other one hangs for a while. The
/// notice waits for both and tells of both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_notice_tells_of_all_the_agents_once_each_is_settled() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let held = Resting::new(&case, "held", &case.own).await;
    let free = Resting::new(&case, "free", &case.other).await;
    let _window = case.closes().await;
    for account in [&case.own, &case.other] {
        case.since_the_reading(account, Now::Plan);
    }
    fs::write(case.own.home.join(HANGS), "").unwrap();
    case.core.restart();
    let service = case.hears_notices();
    let shown = || service.notifications.test_shown();
    case.come_back(&[&free]).await;
    assert_eq!(free.line(&case.core).await, "continued");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(shown().is_empty(), "one of the two still waits");
    fs::remove_file(case.own.home.join(HANGS)).unwrap();
    case.come_back(&[&held]).await;
    wait("the notice", || (!shown().is_empty()).then_some(())).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let notices = shown();
    println!("one of two waited, the notices: {notices:?}");
    assert_eq!(notices.len(), 1, "{notices:?}");
    let resumed = notices[0].matches("session resumed").count();
    assert_eq!(resumed, 2, "{notices:?}");
}

/// Event: the client hangs, the person continues the session by hand, and just then the client names
/// the plan. Whichever comes first, one process goes on with the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_and_a_late_answer_start_one_agent() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "pressed", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let before = questions(&case.own);
    fs::write(case.own.home.join(HANGS), "").unwrap();
    case.core.restart();
    let mut owner = case.core.owner().await;
    wait("the question to the client that hangs", || {
        (questions(&case.own) > before).then_some(())
    })
    .await;
    case.nobody_launched();
    let press = json!({"role_id": agent.started["role"]["id"], "expect_generation": 1,
        "grace_ms": 0, "session": "resume"});
    let pressed = tokio::spawn(async move {
        owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    fs::remove_file(case.own.home.join(HANGS)).unwrap();
    ok(&pressed.await.unwrap());
    case.come_back(&[&agent]).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
    assert!(terminal_generation(&case.core, &agent.started["terminal"], 2).is_some());
}

/// Event: adehq was closed for the night, so the numbers of the account are ten hours old. The client
/// gives new ones and the agent goes on. On Windows nobody asks Claude Code for them, so there the
/// agent waits for the person.
async fn comes_back_after_a_night(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    (case.own).reading_at(&case.core, 20, now() - 6 * HOUR, now() - 10 * HOUR);
    case.core.restart();
    let line = agent.line(&case.core).await;
    println!("{client:?}, after a night: {line}");
    let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
    if windows && client == AccountClient::ClaudeCode {
        assert_eq!(line, "unavailable");
        let mut owner = case.core.owner().await;
        let row = agent.row(&mut owner).await.expect("its row");
        assert_eq!(row["reason"], "limits_unknown", "{row}");
        agent.goes_on_by_hand(&case, &mut owner).await;
        return;
    }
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

/// Event: the person closes adehq a moment after it has opened, while the clients of one account or
/// of two hang at the question who pays, and opens it again at once. The stop waits for none of them,
/// and the agents come back at that opening.
async fn closes_while_clients_hang(client: AccountClient) {
    // Claude Code is only asked beside an introduced client there, and nobody cuts that question off.
    let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
    if windows && client == AccountClient::ClaudeCode {
        return;
    }
    for hanging in [1, 2] {
        let mut case = Case::of_a_window(client).await;
        let mut agents = Vec::new();
        for (key, account) in [("one", &case.own), ("two", &case.other)]
            .into_iter()
            .take(hanging)
        {
            agents.push(Resting::new(&case, key, account).await);
        }
        let _window = case.closes().await;
        let homes: Vec<_> = [&case.own, &case.other][..hanging]
            .iter()
            .map(|account| {
                case.since_the_reading(account, Now::Plan);
                fs::write(account.home.join(HANGS), "").unwrap();
                account.home.clone()
            })
            .collect();
        let before = [questions(&case.own), questions(&case.other)];
        case.core.restart();
        drop(case.core.owner().await);
        wait("the questions to the clients that hang", || {
            let asked = [questions(&case.own), questions(&case.other)];
            (0..hanging).all(|at| asked[at] > before[at]).then_some(())
        })
        .await;
        let _again = case.closes().await;
        let asked = Instant::now();
        // It stops within `BOUND`, and the next one starts right after it.
        case.core.restart();
        let took = asked.elapsed().as_millis();
        let mut owner = case.core.owner().await;
        println!("{client:?}, {hanging} hang: closed and open again after {took} ms");
        for agent in &agents {
            let row = agent.shown(&mut owner).await;
            assert_eq!(row.as_deref(), Some(WAITS[0]), "{client:?}, {hanging} hang");
        }
        case.nobody_launched();
        for home in homes {
            fs::remove_file(home.join(HANGS)).unwrap();
        }
        case.come_back(&agents.iter().collect::<Vec<_>>()).await;
        for agent in &agents {
            assert_eq!(agent.line(&case.core).await, "continued", "{client:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_waits_for_no_client_that_hangs_claude() {
    closes_while_clients_hang(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_waits_for_no_client_that_hangs_codex() {
    closes_while_clients_hang(AccountClient::Codex).await;
}

/// Claude Code hangs with `mark` while it can be renewing the sign-in. Nobody cuts it off, and the core
/// has nothing left but that one process: its agents are stopped, its windows are let go and its store
/// is closed.
async fn a_close_waits_only_for_the_process(mut case: Case, mark: &str, stands: &str) {
    let home = case.own.home.clone();
    fs::write(home.join(mark), "").unwrap();
    let _ = fs::remove_file(home.join(stands));
    case.core.restart();
    drop(case.core.owner().await);
    wait("the client that hangs", || {
        (home.join(stands).exists()).then_some(())
    })
    .await;
    let trace = case.core.trace.clone();
    let before = trace.0.lock().unwrap().len();
    let _again = case.closes().await;
    let asked = Instant::now();
    let lifetime = case.core.lifetime.clone();
    let stop = thread::spawn(move || lifetime.stop(ade_platform::SHUTDOWN_BUDGET));
    let closed = Stage::Core("store.closed");
    wait("the closed store", || {
        let trace = trace.0.lock().unwrap();
        trace[before..]
            .iter()
            .any(|event| event.stage == closed)
            .then_some(())
    })
    .await;
    println!(
        "{mark}: the store is closed after {} ms",
        asked.elapsed().as_millis()
    );
    is_told_that_it_closed(&case).await;
    assert!(asked.elapsed() < BOUND, "the window waited for the client");
    assert!(!stop.is_finished(), "it left the client behind");
    assert!(!home.join(CUT_OFF).exists(), "it can be renewing");
    fs::remove_file(home.join(mark)).unwrap();
    assert_eq!(stop.join().unwrap().unwrap(), Stopped::Graceful);
    println!(
        "{mark}: the core has ended after {} ms",
        asked.elapsed().as_millis()
    );
    assert!(!home.join(CUT_OFF).exists(), "it can be renewing");
    case.nobody_launched();
}

/// Event: the same after a night, and Claude Code hangs at the question about its limits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_waits_only_for_the_process_of_a_client_that_can_renew() {
    // Nobody asks there for the limits.
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let _agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    (case.own).reading_at(&case.core, 20, now() - 6 * HOUR, now() - 10 * HOUR);
    a_close_waits_only_for_the_process(case, HANGS_AT_LIMITS, STANDS_AT_LIMITS).await;
}

/// Event: the same with a Claude Code of before 2.1.334, whose answer to who is signed in renews a
/// sign-in that has run out in every folder, also right after numbers that proved it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_cuts_off_no_status_of_a_version_that_renews() {
    let case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let _agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    fs::write(case.core.root.path().join(CLAUDE_VERSION), "2.1.330").unwrap();
    case.since_the_reading(&case.own, Now::Plan);
    a_close_waits_only_for_the_process(case, HANGS, ASKED_WHO).await;
}

/// Event: the same with an account of an organisation, whose client is only asked who is signed in,
/// beside one that is introduced first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_waits_only_for_the_process_beside_an_introduced_client() {
    let case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let _agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    on_a_plan_without_numbers(&case.core, &case.own, false);
    a_close_waits_only_for_the_process(case, HANGS, ASKED_WHO).await;
}

/// What the window goes by, and what holds a start back (core-ipc 1.5).
async fn is_told_that_it_closed(case: &Case) {
    wait("the word that the store is closed", || {
        let record = case.core.lifetime.running().unwrap()?;
        record.shutdown_ready.map(drop)
    })
    .await;
}

/// Event: the window has gone while the core still waits for a client that it must not cut off, and
/// the person opens adehq within that half minute. A second core does not start beside the first one
/// and starts nobody. Once the client has ended the core starts, and each agent comes back once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_opening_within_the_last_half_minute_brings_each_agent_back_once() {
    let mut case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let first = Resting::new(&case, "first", &case.own).await;
    let second = Resting::new(&case, "second", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    // A client that is not cut off, on an account whose room is known once it has answered.
    let (mark, stands) = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        (HANGS, ASKED_WHO)
    } else {
        (case.own).reading_at(&case.core, 20, now() - 6 * HOUR, now() - 10 * HOUR);
        (HANGS_AT_LIMITS, STANDS_AT_LIMITS)
    };
    let home = case.own.home.clone();
    fs::write(home.join(mark), "").unwrap();
    let _ = fs::remove_file(home.join(stands));
    case.core.restart();
    drop(case.core.owner().await);
    wait("the client that hangs", || {
        home.join(stands).exists().then_some(())
    })
    .await;
    let _again = case.closes().await;
    let asked = case.core.lifetime.stop_in_order(Duration::ZERO);
    assert!(asked.is_err(), "the client still hangs: {asked:?}");
    is_told_that_it_closed(&case).await;

    let beside = case.core.machine.another_instance();
    let refused = thread::spawn(move || crate::supervisor::run(beside, Default::default()));
    let refused = refused.join().unwrap().unwrap_err();
    assert_eq!(refused.exit_status(), 3, "{refused}");
    case.nobody_launched();

    let answers = thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        fs::remove_file(home.join(mark)).unwrap();
    });
    case.core.restart();
    answers.join().unwrap();
    case.come_back(&[&first, &second]).await;
    // Nobody brings them back once more.
    tokio::time::sleep(Duration::from_secs(3)).await;
    case.nobody_launched();
}

impl Case {
    /// The next core finds the store as `lost` has it, not as the ordered stop left it.
    fn starts_from(&mut self, lost: &Path) {
        let state = self.core.service().platform.paths.dirs().state.clone();
        assert_eq!(self.core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
        (self.core.thread.take().unwrap().join().unwrap()).unwrap();
        // A new file: a connection that is still open to the old one would hold its lock.
        wait_blocking("the first core's last hold on its store", || {
            fs::remove_file(state.join("ade.sqlite3")).is_ok()
        });
        for name in ["ade.sqlite3-wal", "ade.sqlite3-shm"] {
            let _ = fs::remove_file(state.join(name));
        }
        fs::copy(lost, state.join("ade.sqlite3")).unwrap();
        let platform = self.core.machine.another_instance();
        {
            // The copy is not in WAL mode, and the store of a crashed core is.
            let guard = platform.lifetime.acquire_instance().unwrap();
            drop(crate::store::Store::open(platform.paths.as_ref(), &guard).unwrap());
        }
        let bin = self.core.root.path().canonicalize().unwrap().join("bin");
        let files = self.core.program_files.as_deref();
        let without = self.core.without_program_files;
        let machine = self.core.machine.another_instance();
        let (service, thread) = Core::serve(machine, &bin, files, without, None);
        self.core.service = service;
        self.core.thread = Some(thread);
    }
}

/// Event: the core dies while it stops, after the agents to bring back are stored and before its own
/// end is. The window has gone. The next opening brings back the agent whose plan pays, and names the
/// one whose account pays by a key by now, with that reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_that_dies_in_the_stop_loses_no_agent_of_the_list() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let free = Resting::new(&case, "free", &case.own).await;
    let keyed = Resting::new(&case, "keyed", &case.other).await;
    let _window = case.closes().await;
    for account in [&case.own, &case.other] {
        case.since_the_reading(account, Now::Plan);
    }
    let method = methods(client).1[0];
    fs::write(case.other.home.join(CLAUDE_SIGNED_IN_WITH), method).unwrap();
    // What the disk holds at that moment.
    let lost = case.core.root.path().join("at-the-crash.sqlite3");
    let copy = [lost.to_str().unwrap()];
    case.core.db().execute("VACUUM INTO ?1", copy).unwrap();
    case.starts_from(&lost);
    case.come_back(&[&free]).await;
    assert_eq!(free.line(&case.core).await, "continued");
    assert_eq!(keyed.line(&case.core).await, "unavailable");
    let mut owner = case.core.owner().await;
    let row = keyed.row(&mut owner).await.unwrap();
    assert_eq!(row["reason"], "key", "{row}");
    case.nobody_launched();
}

/// Waits until adehq has an outcome in its hand that is not stored yet.
async fn is_held(held: &crate::supervisor::HeldOutcome) {
    wait("the outcome", || {
        held.reached.load(Ordering::SeqCst).then_some(())
    })
    .await;
}

async fn is_let_go(held: &crate::supervisor::HeldOutcome) {
    held.released.store(true, Ordering::SeqCst);
    wait("its end", || {
        held.settled.load(Ordering::SeqCst).then_some(())
    })
    .await;
}

/// Event: the client names a key just as the person closes adehq again. The list of that close stays as
/// it is, with its tabs, and the next opening goes by it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_during_the_next_close_leaves_its_list_alone() {
    let client = AccountClient::ClaudeCode;
    if !events(client).contains(&Now::Key) {
        return;
    }
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    fs::write(case.own.home.join(HANGS), "").unwrap();
    case.core.restart();
    drop(case.core.owner().await);
    let service = case.core.service();
    let held = service.hold_outcome();
    fs::write(
        case.own.home.join(CLAUDE_SIGNED_IN_WITH),
        methods(client).1[0],
    )
    .unwrap();
    fs::remove_file(case.own.home.join(HANGS)).unwrap();
    is_held(&held).await;
    let _again = case.closes().await;
    let store = service.store_handle().unwrap();
    let list = || store.lock().unwrap().restore_list().unwrap();
    let of_the_close = list().expect("the list of the close");
    assert!(of_the_close.committed && !of_the_close.tabs.is_empty());
    is_let_go(&held).await;
    assert_eq!(list().as_ref(), Some(&of_the_close));
    drop((store, service));
    fs::write(case.own.home.join(CLAUDE_SIGNED_IN_WITH), methods(client).0).unwrap();
    case.core.restart();
    case.come_back(&[&agent]).await;
    assert_eq!(agent.line(&case.core).await, "continued");
}

/// When the person starts the agent.
enum Pressed {
    /// The answer is there already, and only its row is not.
    WithTheAnswerInHand,
    /// No look at the rows comes between the start and the answer.
    JustBefore,
    /// The look at the rows has taken the agent off the list.
    LongBefore,
}

/// Event: the client is asked, the person starts the agent by hand meanwhile, and then the client names
/// `method`, a key or nobody. The agent works, so no row says that it was not started.
async fn is_pressed_before_the_answer(method: &str, pressed: Pressed) {
    let client = AccountClient::ClaudeCode;
    if !events(client).contains(&Now::Key) {
        return;
    }
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    fs::write(case.own.home.join(HANGS), "").unwrap();
    let before = questions(&case.own);
    case.core.restart();
    let mut owner = case.core.owner().await;
    let service = case.core.service();
    wait("the question", || {
        (questions(&case.own) > before).then_some(())
    })
    .await;
    agent.is_silent(&case, &mut owner).await;
    let answers = || {
        fs::write(case.own.home.join(CLAUDE_SIGNED_IN_WITH), method).unwrap();
        fs::remove_file(case.own.home.join(HANGS)).unwrap();
    };
    match pressed {
        Pressed::WithTheAnswerInHand => {
            let held = service.hold_outcome();
            answers();
            is_held(&held).await;
            // The person has not read of the key yet, so this press is only told of it.
            let told = agent.is_pressed(&case, &case.own, Some("silent")).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            is_let_go(&held).await;
            let told = told.await.unwrap();
            assert_eq!(told["error"]["details"]["reason"], "key_pays", "{told}");
            case.nobody_launched();
            let started = agent.is_pressed(&case, &case.own, Some("key")).await;
            case.come_back(&[&agent]).await;
            ok(&started.await.unwrap());
            agent.waits_no_more(&mut owner).await;
        }
        Pressed::JustBefore => {
            service.hold_rows();
            let started = agent.is_pressed(&case, &case.own, Some("silent")).await;
            case.come_back(&[&agent]).await;
            wait("the person's start", || {
                terminal_generation(&case.core, &agent.started["terminal"], 2)
            })
            .await;
            // The start itself has ended the row.
            agent.waits_no_more(&mut owner).await;
            answers();
            agent.waits_no_more(&mut owner).await;
            ok(&started.await.unwrap());
        }
        Pressed::LongBefore => {
            let started = agent.is_pressed(&case, &case.own, Some("silent")).await;
            case.come_back(&[&agent]).await;
            agent.waits_no_more(&mut owner).await;
            ok(&started.await.unwrap());
            // The agent is off the list, and adehq still goes through this answer to its end.
            let held = service.hold_outcome();
            answers();
            is_held(&held).await;
            is_let_go(&held).await;
        }
    }
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        assert_eq!(agent.shown(&mut owner).await, None, "the agent works");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_after_the_persons_press_puts_no_row_back() {
    let key = methods(AccountClient::ClaudeCode).1[0];
    is_pressed_before_the_answer(key, Pressed::LongBefore).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_in_hand_at_the_persons_press_puts_no_row_back() {
    let key = methods(AccountClient::ClaudeCode).1[0];
    is_pressed_before_the_answer(key, Pressed::WithTheAnswerInHand).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_names_nobody_after_the_persons_press_puts_no_row_back() {
    is_pressed_before_the_answer(NAMES_NOBODY, Pressed::LongBefore).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_names_nobody_just_after_the_persons_press_leaves_no_row() {
    is_pressed_before_the_answer(NAMES_NOBODY, Pressed::JustBefore).await;
}

/// Event: adehq has just started the agent again and has not stored that yet, and the look at the rows
/// finds it running. That is no start by the person, and the row says that the session goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_look_at_the_rows_takes_no_agent_away_that_adehq_brings_back() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    fs::write(case.own.home.join(HANGS), "").unwrap();
    case.core.restart();
    let mut owner = case.core.owner().await;
    let held = case.core.service().hold_outcome();
    fs::remove_file(case.own.home.join(HANGS)).unwrap();
    is_held(&held).await;
    case.come_back(&[&agent]).await;
    // Several looks at the rows, one a second.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(agent.shown(&mut owner).await.as_deref(), Some(WAITS[0]));
    is_let_go(&held).await;
    assert_eq!(agent.line(&case.core).await, "continued");
}
