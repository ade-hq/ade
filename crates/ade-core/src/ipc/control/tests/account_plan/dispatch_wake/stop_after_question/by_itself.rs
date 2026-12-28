//! A start that nobody pressed, on Codex after another agent has stopped at the limit there: one
//! question to the account, and without an answer only where work past the plan costs nothing.
use super::*;

/// What is known of the money when Codex gives no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Money {
    /// No credits, and the person has said that nothing tops them up.
    Off,
    /// No credits, and nobody has said whether something tops them up.
    TopUpUnknown,
}

const MONEY: [Money; 2] = [Money::Off, Money::TopUpUnknown];

fn credits(core: &Core, account: &Account, money: Money) {
    let top_up = (money == Money::Off).then_some("off");
    under_lock(core, || {
        let db = core.db();
        let changed = db.execute(
            "UPDATE accounts SET overage = 'none', codex_top_up = ?2 WHERE id = ?1",
            params![account.id, top_up],
        );
        assert_eq!(changed.unwrap(), 1);
        let changed = db.execute(
            r#"UPDATE account_readings SET reading = json_set(reading, '$.codex_credits',
                json('{"balance":0,"unlimited":false}')) WHERE account_id = ?1"#,
            [&account.id],
        );
        assert_eq!(changed.unwrap(), 1);
    });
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
            let scene = Scene::new(Failure::NoNetwork).await;
            credits(&scene.core, &scene.account, money);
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
            let scene = Scene::new(Failure::NoNetwork).await;
            credits(&scene.core, &scene.account, Money::Off);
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
    let scene = Scene::new(Failure::NoNetwork).await;
    credits(&scene.core, &scene.account, Money::Off);
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let refusal = check(&scene, Gates::StrictHandover).expect_err("started on old room");
    assert_eq!(refusal["details"]["reason"], "vendor_limit_unknown");
    assert_eq!(scene.program.questions() - asked, 1);
}

/// The person closed the window with agents in it, and another one of their account had come to its
/// limit since the room was last asked for.
struct Window {
    core: Core,
    program: Program,
    launches: mpsc::Receiver<Launch>,
    account: Account,
    agents: Vec<Value>,
}

impl Window {
    /// The agents work in projects of their own.
    async fn closed(agents: &[&str], stopped: bool, money: Money) -> Self {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nvendor_command_timeout_ms = 12000\n\
             reading_min_interval_ms = 30000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let (program, launches) = Program::start(&core, Failure::NoNetwork);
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
        let asked_at = now();
        answered(&core, &account, 20, Some(asked_at + HOUR), asked_at);
        after(asked_at).await;
        let (other, launch) = started.remove(0);
        if stopped {
            codex_reaches_limit(&core, &account, &other, &launch).await;
        }
        // The person has stopped that one, so the window does not bring it back.
        ok(&owner
            .mutation("agent.stop", stop(&other), Uuid::now_v7())
            .await);
        credits(&core, &account, money);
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
        let mut owner = self.core.owner().await;
        let asked = self.program.questions() - asked;
        let status = owner.req("core.status", json!({})).await;
        let summary = &ok(&status)["restore_summary"];
        println!("ADE1108 the window opens, {asked} questions: {summary}");
        let summary = summary.as_array().unwrap().clone();
        assert_eq!(summary.len(), self.agents.len(), "{summary:?}");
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

    fn none_back(&self, summary: &[Value]) {
        assert!(self.launches.try_recv().is_err(), "started on old room");
        for (role, line) in self.agents.iter().zip(summary) {
            assert_eq!(line["state"], "waiting_limit", "{summary:?}");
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
    window.none_back(&summary);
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
}

/// The agent stays in the list, and the person's own press puts the question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_leaves_the_start_to_the_person_where_it_may_cost_money() {
    let mut window = Window::closed(&["one"], true, Money::TopUpUnknown).await;
    window.program.fail(&window.account);
    let (mut owner, asked, summary) = window.opens().await;
    window.none_back(&summary);
    assert_eq!(asked, 1);
    assert!(summary[0]["resets_at"].is_null(), "{summary:?}");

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
            window.none_back(&summary);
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
