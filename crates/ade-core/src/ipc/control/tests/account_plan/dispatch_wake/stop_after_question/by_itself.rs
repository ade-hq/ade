//! A start that nobody pressed, on Codex after another agent has stopped at the limit there: one
//! question to the account, and without an answer only where work past the plan costs nothing.
use super::*;

mod codex_proof;
mod said_off;
mod silent_accounts;

/// What is known of the money when Codex gives no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Money {
    /// No credits, and the person has said that nothing tops them up.
    Off,
    /// No credits, and nobody has said whether something tops them up.
    TopUpUnknown,
}

const MONEY: [Money; 2] = [Money::Off, Money::TopUpUnknown];

async fn credits(core: &Core, owner: &mut Client, account: &Account, money: Money) {
    // Only metadata matters for the fake file-backed sign-in.
    fs::write(account.home.join("auth.json"), "{}").unwrap();
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await);
    if money == Money::Off {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id, "codex_top_up":"off"}),
            )
            .await);
    } else {
        // Keep the person's existing overage setting with no separate top-up answer.
        under_lock(core, || {
            let changed = core.db().execute(
                "UPDATE accounts SET codex_top_up = NULL WHERE id = ?1",
                [&account.id],
            );
            assert_eq!(changed.unwrap(), 1);
        });
    }
    let file = account.home.join(CODEX_LIMIT_ANSWER);
    let answer = json!({"rateLimits":{
        "limitId":"codex",
        "primary":{"usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600},
        "credits":{"hasCredits":false,"balance":"0","unlimited":false},
    }});
    fs::write(&file, answer.to_string()).unwrap();
    let service = core.service();
    let id = account.id.clone();
    let since = now();
    // Ask for this answer even if starting the fixture already saved a reading.
    let reply = tokio::task::spawn_blocking(move || service.read_limits_after_stop(&id, since))
        .await
        .unwrap()
        .unwrap();
    fs::remove_file(file).unwrap();
    let reading = reply
        .reading
        .expect("the fake Codex answered before the stop");
    let credits = reading.codex_credits.expect("the answer included credits");
    assert_eq!(
        credits
            .balance
            .as_ref()
            .and_then(serde_json::Number::as_f64),
        Some(0.0)
    );
    assert_eq!(credits.unlimited, Some(false));
    assert_eq!(credits.has_credits, Some(false));
    let store = core.service().store_handle().unwrap();
    let evidence = store
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap()
        .charges
        .evidence;
    assert_eq!(
        evidence.program.map(|answer| answer.answer),
        Some(crate::accounts::extra_usage::ProgramAnswer::ZeroCredits)
    );
    after(now()).await;
}

async fn stopped_with_credits(money: Money) -> Scene {
    let (core, program, launches, mut team) = Scene::ready(Failure::NoNetwork).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    credits(&core, &mut team.owner, &account, money).await;
    Scene::stopped_with_reading(core, (program, launches), team, (account, worker, first)).await
}

/// A page that knows that a limit can stay unknown as the window opens.
async fn new_page(core: &Core) -> Client {
    let features: Vec<&str> = FEATURES
        .iter()
        .copied()
        .chain(["restore_limit_unknown"])
        .collect();
    core.hello(core.owner_pid, None, &features).await.0
}

async fn lines(page: &mut Client) -> Vec<Value> {
    let status = page.req("core.status", json!({})).await;
    let summary = &ok(&status)["restore_summary"];
    summary.as_array().cloned().unwrap_or_default()
}

/// What became of this many agents, once adehq knows it of each.
async fn whole_summary(page: &mut Client, agents: usize) -> Vec<Value> {
    let until = Instant::now() + BOUND;
    loop {
        let status = page.req("core.status", json!({})).await;
        let result = ok(&status);
        let summary = result["restore_summary"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if summary.len() == agents && result["core"]["state"] == "ready" {
            return summary;
        }
        assert!(Instant::now() < until, "{status}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn check(scene: &Scene, gates: Gates) -> std::result::Result<(), Value> {
    let service = scene.core.service();
    let (id, project) = (scene.account.id.clone(), scene.team.project.clone());
    std::thread::spawn(move || service.check_start_gates(&id, Some(&project), gates))
        .join()
        .unwrap()
        .map_err(|refusal| json!(refusal))
}

/// An agent asks for a start, and Codex says nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_start_asks_once_after_the_stop_and_goes_only_where_it_costs_nothing() {
    for gates in [Gates::Asked, Gates::AskedOnOwn] {
        for money in MONEY {
            let scene = stopped_with_credits(money).await;
            scene.program.fail(&scene.account);
            let asked = scene.program.questions();
            let passed = check(&scene, gates);
            println!("ADE1108 {gates:?}, {money:?}, no answer: {passed:?}");
            assert_eq!(
                scene.program.questions() - asked,
                1,
                "started on old room: {gates:?}, {money:?}"
            );
            match money {
                Money::Off => assert!(passed.is_ok(), "{gates:?}: {passed:?}"),
                Money::TopUpUnknown => {
                    let refusal = passed.expect_err("started where it may cost money");
                    assert_eq!(refusal["details"]["reason"], "vendor_limit_unknown");
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_start_goes_by_what_codex_says_after_the_stop() {
    for gates in [Gates::Asked, Gates::AskedOnOwn] {
        for percent in [20, 100] {
            let scene = stopped_with_credits(Money::Off).await;
            scene.says(percent);
            let asked = scene.program.questions();
            let passed = check(&scene, gates);
            assert_eq!(
                scene.program.questions() - asked,
                1,
                "started on old room: {gates:?}, {percent} %"
            );
            if percent == 20 {
                assert!(passed.is_ok(), "{gates:?}: {passed:?}");
            } else {
                let refusal = passed.expect_err("started on a used-up account");
                assert_eq!(refusal["details"]["reason"], "vendor_limit_reached");
            }
        }
    }
}

/// adehq tries such a start again later, so it waits for an answer whatever the money.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_road_that_tries_again_passes_no_stop_on_old_room() {
    let scene = stopped_with_credits(Money::Off).await;
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let refusal = check(&scene, Gates::StrictHandover).expect_err("started on old room");
    assert_eq!(refusal["details"]["reason"], "vendor_limit_unknown");
    assert_eq!(scene.program.questions() - asked, 1);
}

fn names_the_reset(core: &Core, role: &Value, reset: i64) {
    let limit = json!({"kind":"usage_limit", "resets_at":timestamp(reset),
        "source":"session_file"});
    under_lock(core, || {
        let changed = core.db().execute(
            "UPDATE generations
             SET launch = json_set(launch, '$.adapter.binding.limit', json(?2))
             WHERE terminal_id = ?1",
            params![role["terminal"]["id"].as_str().unwrap(), limit.to_string()],
        );
        assert_eq!(changed.unwrap(), 1);
    });
}

/// The person closed the window with agents in it, and another one of their account had come to its
/// limit since the room was last asked for.
struct Window {
    core: Core,
    _close_owner: Client,
    program: Program,
    launches: mpsc::Receiver<Launch>,
    account: Account,
    agents: Vec<Value>,
}

impl Window {
    /// The agents work in projects of their own.
    async fn closed(agents: &[&str], stopped: bool, money: Money) -> Self {
        Self::closed_at(agents, stopped.then_some(None), money).await
    }

    /// `stop_at`: the other agent has stopped, with this reset if its stop named one.
    async fn closed_at(agents: &[&str], stop_at: Option<Option<i64>>, money: Money) -> Self {
        Self::closed_with_failure(agents, stop_at, money, Failure::NoNetwork).await
    }

    async fn closed_with_failure(
        agents: &[&str],
        stop_at: Option<Option<i64>>,
        money: Money,
        failure: Failure,
    ) -> Self {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nvendor_command_timeout_ms = 12000\n\
             reading_min_interval_ms = 30000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let (program, launches) = Program::start(&core, failure);
        let mut owner = core.owner().await;
        let account = Account::create_codex(&mut owner, "codex-one").await;
        account.catalogue(&["gpt-6.2-sol"]);
        let mut started = Vec::new();
        for key in ["team"].iter().chain(agents) {
            let project = core.project(key);
            let role = start_codex(&mut owner, &project, &account, key).await;
            let launch = launches.recv_timeout(BOUND).unwrap();
            write_codex_rollout(&account, &launch);
            prove_codex(&core, &role["terminal"], &launch, false).await;
            can_go_on(&core, &role).await;
            started.push((role, launch));
        }
        credits(&core, &mut owner, &account, money).await;
        let (other, launch) = started.remove(0);
        if let Some(reset) = stop_at {
            codex_reaches_limit(&core, &account, &other, &launch).await;
            if let Some(reset) = reset {
                names_the_reset(&core, &other, reset);
            }
        }
        // The person has stopped that one, so the window does not bring it back.
        ok(&owner
            .mutation("agent.stop", stop(&other), Uuid::now_v7())
            .await);
        let agents: Vec<Value> = started.into_iter().map(|(role, _)| role).collect();
        under_lock(&core, || {
            for role in &agents {
                let waits = core.db().execute(
                    "UPDATE generations
                     SET launch = json_set(launch, '$.adapter.binding.state', 'waiting_input')
                     WHERE terminal_id = ?1 AND n = 1",
                    [role["terminal"]["id"].as_str()],
                );
                assert_eq!(waits.unwrap(), 1);
            }
        });
        let closed = owner
            .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
            .await;
        assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
        assert_eq!(
            ok(&closed)["stopped"].as_array().unwrap().len(),
            agents.len(),
            "{closed}"
        );
        Self {
            core,
            _close_owner: owner,
            program,
            launches,
            account,
            agents,
        }
    }

    fn says(&self, percent: u8) {
        let answer = json!({"rateLimits":{"limitId":"codex","primary":{
            "usedPercent":percent,"windowDurationMins":300,"resetsAt":now()/1000+3600,
        }}});
        fs::write(
            self.account.home.join(CODEX_LIMIT_ANSWER),
            answer.to_string(),
        )
        .unwrap();
    }

    /// The person opens the window again: how often Codex was asked, and the line of each agent.
    async fn opens(&mut self) -> (Client, usize, Vec<Value>) {
        let asked = self.program.questions();
        self.core.restart();
        let owner = self.core.owner().await;
        let mut page = new_page(&self.core).await;
        let summary = whole_summary(&mut page, self.agents.len()).await;
        let asked = self.program.questions() - asked;
        println!("ADE1108 the window opens, {asked} questions: {summary:?}");
        (owner, asked, summary)
    }

    fn all_back(&self, summary: &[Value]) {
        for (role, line) in self.agents.iter().zip(summary) {
            assert_eq!(line["state"], "continued", "{summary:?}");
            self.launches.recv_timeout(BOUND).unwrap();
            assert!(terminal_generation(&self.core, &role["terminal"], 2).is_some());
        }
        assert!(self.launches.try_recv().is_err(), "an agent began twice");
    }

    fn none_back(&self, summary: &[Value], state: &str) {
        assert!(self.launches.try_recv().is_err(), "started on old room");
        for (role, line) in self.agents.iter().zip(summary) {
            assert_eq!(line["state"], state, "{summary:?}");
            assert!(terminal_generation(&self.core, &role["terminal"], 2).is_none());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_brings_an_agent_back_once_its_account_shows_room_after_the_stop() {
    let mut window = Window::closed(&["one"], true, Money::TopUpUnknown).await;
    window.says(20);
    let (_owner, asked, summary) = window.opens().await;
    assert_eq!(asked, 1, "started on old room");
    window.all_back(&summary);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_leaves_an_agent_down_whose_account_is_used_up_after_the_stop() {
    let mut window = Window::closed(&["one"], true, Money::Off).await;
    window.says(100);
    let (_owner, asked, summary) = window.opens().await;
    window.none_back(&summary, "waiting_limit");
    assert_eq!(asked, 1);
    assert!(summary[0]["resets_at"].is_string(), "{summary:?}");
}

/// Codex gives no answer, and work past the plan costs nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_brings_an_agent_back_without_an_answer_where_it_costs_nothing() {
    let mut window = Window::closed(&["one"], true, Money::Off).await;
    window.program.fail(&window.account);
    let (_owner, asked, summary) = window.opens().await;
    assert_eq!(asked, 1, "started on old room");
    window.all_back(&summary);
    codex_proof::assert_no_room_after_the_question(&window.core, &window.account);
}

/// The agent stays in the list, and the person's own press puts the question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_leaves_the_start_to_the_person_where_it_may_cost_money() {
    let mut window = Window::closed(&["one"], true, Money::TopUpUnknown).await;
    window.program.fail(&window.account);
    let (mut owner, asked, summary) = window.opens().await;
    window.none_back(&summary, "limit_unknown");
    assert_eq!(asked, 1);
    assert!(summary[0]["resets_at"].is_null(), "{summary:?}");
    // A page from before this state would have no words for it.
    let old = lines(&mut owner).await;
    assert_eq!(old[0]["state"], "waiting_limit", "{old:?}");
    assert!(old[0]["resets_at"].is_null(), "{old:?}");
    // Nobody knows that the account is used up, so its tab does not say so.
    let tabs = owner.req("terminal.list", json!({})).await;
    let tab = ok(&tabs)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == window.agents[0]["terminal"]["id"])
        .cloned()
        .unwrap();
    assert!(tab["restore_limit"].is_null(), "{tab}");

    let mut press = stop(&window.agents[0]);
    press["session"] = json!("resume");
    let answer = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    assert_eq!(answer["ok"], false, "started without a question: {answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    assert!(details[OFFER]["offer_id"].is_string(), "{answer}");
}

/// The other agent's stop has named its reset, so the time is known although Codex gives no answer.
/// The person's own press still asks as at any stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_names_the_reset_that_a_stop_has_named_where_codex_is_silent() {
    let reset = now() + 2 * HOUR;
    let mut window = Window::closed_at(&["one"], Some(Some(reset)), Money::TopUpUnknown).await;
    window.program.fail(&window.account);
    let (mut owner, asked, summary) = window.opens().await;
    window.none_back(&summary, "waiting_limit");
    assert_eq!(asked, 1);
    assert_eq!(summary[0]["resets_at"], timestamp(reset), "{summary:?}");

    let mut press = stop(&window.agents[0]);
    press["session"] = json!("resume");
    let answer = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    assert!(details[OFFER]["offer_id"].is_string(), "{answer}");
}

/// The same where work past the plan costs nothing: the other agent's reset does not hold this one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_it_costs_nothing_the_reset_of_another_agent_holds_nobody_back() {
    let reset = now() + 2 * HOUR;
    let mut window = Window::closed_at(&["one"], Some(Some(reset)), Money::Off).await;
    window.program.fail(&window.account);
    let (_owner, asked, summary) = window.opens().await;
    assert_eq!(asked, 1);
    window.all_back(&summary);
}

/// Two agents in two projects share the account, and it is asked once for both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_asks_an_account_once_for_all_its_agents() {
    for fails in [true, false] {
        let mut window = Window::closed(&["one", "two"], true, Money::TopUpUnknown).await;
        if fails {
            window.program.fail(&window.account);
        } else {
            window.says(20);
        }
        let (_owner, asked, summary) = window.opens().await;
        if fails {
            window.none_back(&summary, "limit_unknown");
        } else {
            window.all_back(&summary);
        }
        assert_eq!(asked, 1, "one question for the account, no answer: {fails}");
    }
}

/// Nobody has stopped there since the last answer: as before, nobody is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_brings_an_agent_back_without_a_question_where_nobody_has_stopped() {
    let mut window = Window::closed(&["one"], false, Money::TopUpUnknown).await;
    window.program.fail(&window.account);
    let (_owner, asked, summary) = window.opens().await;
    assert_eq!(asked, 0);
    window.all_back(&summary);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn window_restore_holds_a_stale_full_reading_without_a_plan_or_proof() {
    use crate::accounts::gate::asked_refusal;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let codex = Account::create_codex(&mut owner, "full-codex").await;
    let reset = (now() / 1000 + 3600) * 1000;
    let at = now();
    let service = core.service();
    for account in [&pair.first, &codex] {
        account.reading_at(&core, 100, reset, at - 10 * 60_000);
        let handle = service.store_handle().unwrap();
        let store = handle.lock().unwrap();
        let row = store.account(&account.id).unwrap().unwrap();
        let refused = asked_refusal(&service, &store, &row, None, at, Gates::StrictRestore)
            .unwrap()
            .expect("a full window holds restore even after the reading goes stale");
        assert_eq!(
            refused.details.get("reason").and_then(Value::as_str),
            Some("vendor_limit_reached"),
            "{refused:?}"
        );
        assert_eq!(
            refused.details.get("resets_at").and_then(Value::as_str),
            Some(timestamp(reset).as_str()),
            "{refused:?}"
        );
    }
    assert_no_launch(&core);
}
