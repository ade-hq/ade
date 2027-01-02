//! A person presses on an account whose room was asked for before an agent stopped at its limit.
use super::{
    failed_read::{Failure, HOUR, Program, after, answered},
    *,
};
use crate::accounts::{extra_usage::PRESSED_CHARGE_WAIT, gate::Gates};

mod at_work;
mod by_agents;
mod by_itself;
mod late_yes;
mod other_roads;
mod visible_limits;
mod waiting_letter;

const OFFER: &str = "confirm_unknown_limit";

/// The ways of a person to start work on the account.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Road {
    Resume,
    New,
    /// A role that does not work there yet.
    Start,
}

const ROADS: [Road; 3] = [Road::Resume, Road::New, Road::Start];

/// The same in a project with a plan of accounts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Planned {
    /// A role that starts on the account that the person names.
    Named,
    /// The person names no account, so the plan chooses.
    Unnamed,
    /// The person says that the plan chooses.
    ByPlan,
    /// The session goes on where the person has put it.
    Resume,
    ResumeByPlan,
    /// The same role in a new session.
    New,
}

const PLANNED: [Planned; 6] = [
    Planned::Named,
    Planned::Unnamed,
    Planned::ByPlan,
    Planned::Resume,
    Planned::ResumeByPlan,
    Planned::New,
];

impl Planned {
    fn by_plan(self) -> bool {
        matches!(self, Self::ByPlan | Self::ResumeByPlan)
    }
}

/// Who settles the account of a press, and with it the answer that carries the question.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Settled {
    /// The request, the person's saved choice or the running session: that account is refused.
    Account,
    /// The project's plan of accounts: it has no launch left.
    Plan,
}

/// The whole question about unknown limits, with the id of its offer.
fn question(answer: &Value, account: &Account, name: &str, settled: Settled) -> Value {
    let (code, reason) = match settled {
        Settled::Account => ("account_unusable", "vendor_limit_unknown"),
        Settled::Plan => ("no_account", "no_eligible_option"),
    };
    assert_eq!(answer["ok"], false, "started without a question: {answer}");
    let refusal = &answer["error"];
    assert_eq!(refusal["code"], code, "{answer}");
    assert_eq!(refusal["admitted"], false, "{answer}");
    let details = &refusal["details"];
    assert_eq!(details["reason"], reason, "{answer}");
    assert_eq!(details["account_id"], account.id, "{answer}");
    let offer = &details[OFFER];
    assert!(offer["offer_id"].is_string(), "{answer}");
    assert_eq!(offer["account_name"], name, "{answer}");
    assert_eq!(offer["may_charge_extra"], true, "{answer}");
    offer["offer_id"].clone()
}

/// Each start of an agent after the first `before`, as terminal and generation. The core's trace has
/// it before the program is made, so also where the client has not reported itself yet.
fn starts(core: &Core, before: usize) -> Vec<String> {
    let trace = core.trace.0.lock().unwrap();
    let begun = (trace.iter()).filter(|event| event.stage == ade_platform::Stage::SpawnBegin);
    let agents = begun.filter(|event| {
        (event.tag.rsplit_once(':'))
            .is_some_and(|(id, n)| Uuid::parse_str(id).is_ok() && n.parse::<u64>().is_ok())
    });
    agents.skip(before).map(|event| event.tag.clone()).collect()
}

/// The answer's agent began, and it began once.
fn began_once(core: &Core, before: usize, answer: &Value) {
    let terminal = &ok(answer)["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let agent = format!("{id}:{}", terminal["generation"]);
    assert_eq!(
        starts(core, before),
        [agent],
        "one yes, one start: {answer}"
    );
}

/// No agent began.
fn began_nothing(core: &Core, before: usize, answer: &Value) {
    let begun = starts(core, before);
    assert!(begun.is_empty(), "began without a yes, {begun:?}: {answer}");
}

struct Scene {
    core: Core,
    program: Program,
    launches: mpsc::Receiver<Launch>,
    team: Team,
    account: Account,
    worker: Value,
    first: Launch,
    /// How many agents had begun before the newest press.
    begun: usize,
}

impl Scene {
    async fn new(failure: Failure) -> Self {
        Self::with_another(failure, false).await.0
    }

    /// The account showed room. Then its agent stopped at the limit, and a letter waits for it.
    /// `another` agent of the account can have started before that, and works on.
    async fn with_another(failure: Failure, another: bool) -> (Self, Option<(Value, Launch)>) {
        let (core, program, launches, mut team) = Self::ready(failure).await;
        let (account, worker, first) = team.codex(&core, &launches).await;
        let another = if another {
            Some(start_another_codex(&core, &mut team.owner, &account, &launches).await)
        } else {
            None
        };
        let scene = Self::stopped(core, (program, launches), team, (account, worker, first)).await;
        (scene, another)
    }

    async fn ready(failure: Failure) -> (Core, Program, mpsc::Receiver<Launch>, Team) {
        Self::ready_with(failure, "reading_min_interval_ms = 30000\n").await
    }

    async fn ready_with(
        failure: Failure,
        settings: &str,
    ) -> (Core, Program, mpsc::Receiver<Launch>, Team) {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            &format!("recovery_tick_ms = 600000\nvendor_command_timeout_ms = 12000\n{settings}"),
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let (program, launches) = Program::start_with(
            &core,
            failure,
            RebootCodexProcesses::observe(&core).on_launch(),
        );
        let team = Team::start(&core).await;
        (core, program, launches, team)
    }

    /// Another agent of the account came back without a letter and has done nothing since.
    async fn beside_an_idle_agent(failure: Failure) -> (Self, Value) {
        let (scene, idle, _) =
            Self::beside_an_idle_agent_with(failure, "reading_min_interval_ms = 30000\n").await;
        (scene, idle)
    }

    async fn beside_an_idle_agent_with(failure: Failure, settings: &str) -> (Self, Value, Launch) {
        let (core, program, launches, mut team) = Self::ready_with(failure, settings).await;
        let (account, worker, first) = team.codex(&core, &launches).await;
        let project = team.project.clone();
        let role = start_codex(&mut team.owner, &project, &account, "idle").await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &role["terminal"], &launch, false).await;
        can_go_on(&core, &role).await;
        let (idle, resumed) = team.resume(&role, &launches).await;
        let scene = Self::stopped(core, (program, launches), team, (account, worker, first)).await;
        (scene, idle, resumed)
    }

    /// Everybody who works on the account is there. It shows room, and then this agent stops.
    async fn stopped(
        core: Core,
        programs: (Program, mpsc::Receiver<Launch>),
        team: Team,
        work: (Account, Value, Launch),
    ) -> Self {
        let asked_at = now();
        answered(&core, &work.0, 20, Some(asked_at + HOUR), asked_at);
        after(asked_at).await;
        Self::stopped_with_reading(core, programs, team, work).await
    }

    async fn stopped_with_reading(
        core: Core,
        (program, launches): (Program, mpsc::Receiver<Launch>),
        mut team: Team,
        (account, worker, first): (Account, Value, Launch),
    ) -> Self {
        codex_reaches_limit(&core, &account, &worker, &first).await;
        let args = team
            .assignment(&worker, "Dispatch to Codex at its limit")
            .await;
        let given = dispatch(&mut team.owner, args).await;
        assert!(ok(&given)["assignment_id"].is_string(), "{given}");
        assert!(launches.try_recv().is_err());
        let begun = starts(&core, 0).len();
        Self {
            core,
            program,
            launches,
            team,
            account,
            worker,
            first,
            begun,
        }
    }

    /// The stop has a named reset. Codex's record gives none, so its binding holds no limit yet.
    fn names_the_reset(&self, reset: i64) {
        let terminal = &self.worker["terminal"];
        let limit = json!({"kind":"usage_limit", "resets_at":timestamp(reset),
            "source":"session_file"});
        under_lock(&self.core, || {
            let changed = self.core.db().execute(
                "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.binding.limit', json(?2))
                 WHERE terminal_id = ?1",
                params![terminal["id"].as_str().unwrap(), limit.to_string()],
            );
            assert_eq!(changed.unwrap(), 1);
            let held = adapter(&self.core, terminal).unwrap()["binding"]["limit"].clone();
            assert_eq!(held, limit, "the stop does not hold its reset");
        });
    }

    /// The turn of the agent that has been stopped ended at its limit at this time.
    fn stopped_at(&self, at: i64) {
        under_lock(&self.core, || {
            let changed = self.core.db().execute(
                "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.turn.end.at', ?2,
                                       '$.adapter.ended_at_limit_since', ?2,
                                       '$.adapter.binding.session.bound_at', ?3)
                 WHERE terminal_id = ?1 AND json_type(launch, '$.adapter.turn.end') = 'object'
                   AND json_type(launch, '$.adapter.ended_at_limit_since') = 'integer'",
                params![
                    self.worker["terminal"]["id"].as_str().unwrap(),
                    at,
                    timestamp(at - 1000)
                ],
            );
            assert_eq!(changed.unwrap(), 1);
        });
    }

    /// The yes is refused and the stopped agent is still there, so the person can be asked again.
    fn asks_again(&self, answer: &Value) {
        self.nothing_starts(answer);
        let refusal = &answer["error"];
        assert_eq!(
            refusal["details"]["reason"], "unknown_limit_offer_changed",
            "{answer}"
        );
        assert_eq!(refusal["admitted"], false, "{answer}");
        assert!(
            terminal_generation(&self.core, &self.worker["terminal"], 1).is_some(),
            "a yes that does not hold ended the agent: {answer}"
        );
    }

    /// What Codex says from now on when it is asked.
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

    fn args(&self, road: Road) -> (&'static str, Value) {
        if road == Road::Start {
            let args = json!({"project_id":self.team.project, "role":{"key":"other","title":"other"},
                "client":"codex", "account_id":self.account.id, "model":"gpt-6.2-sol",
                "effort":"high", "cwd":{"kind":"project"}, "control":{"set":"worker"}});
            return ("agent.start", args);
        }
        let mut args = stop(&self.worker);
        args["session"] = json!(if road == Road::Resume {
            "resume"
        } else {
            "new"
        });
        ("agent.relaunch", args)
    }

    fn planned(&self, road: Planned) -> (&'static str, Value) {
        let (op, mut args) = self.args(match road {
            Planned::Resume | Planned::ResumeByPlan => Road::Resume,
            Planned::New => Road::New,
            Planned::Named | Planned::Unnamed | Planned::ByPlan => Road::Start,
        });
        if op == "agent.start" {
            args["client_chosen"] = json!(true);
        }
        if matches!(road, Planned::Unnamed | Planned::ByPlan) {
            args.as_object_mut().unwrap().remove("account_id");
        }
        if road.by_plan() {
            args["by_plan"] = json!(true);
        }
        (op, args)
    }

    /// A question of the project's plan about this account, in the field `offer`.
    fn asks_about(&self, answer: &Value, offer: &str) {
        self.nothing_starts(answer);
        let details = &answer["error"]["details"];
        assert_eq!(details["account_id"], self.account.id, "{answer}");
        assert!(details[offer].is_object(), "{answer}");
    }

    async fn press(&mut self, (op, args): &(&str, Value)) -> Value {
        self.begun = starts(&self.core, 0).len();
        let owner = &mut self.team.owner;
        owner.mutation(op, args.clone(), Uuid::now_v7()).await
    }

    fn nothing_starts(&self, answer: &Value) {
        assert!(
            self.launches.try_recv().is_err(),
            "started without a question"
        );
        assert_eq!(answer["ok"], false, "started without a question: {answer}");
        began_nothing(&self.core, self.begun, answer);
    }

    /// The question that says that the limits are unknown.
    fn unknown(&self, answer: &Value) -> Value {
        self.unknown_from(answer, Settled::Account)
    }

    /// The same for a press that is not the newest one of the scene.
    fn unknown_beside(&self, answer: &Value) -> Value {
        question(answer, &self.account, "codex-one", Settled::Account)
    }

    fn unknown_from(&self, answer: &Value, settled: Settled) -> Value {
        self.nothing_starts(answer);
        question(answer, &self.account, "codex-one", settled)
    }

    fn yes(&self, (op, args): &(&'static str, Value), offer: &Value) -> (&'static str, Value) {
        let mut args = args.clone();
        args["expect_account_id"] = json!(self.account.id);
        args[OFFER] = json!({"offer_id":offer, "confirm_extra_charge":true});
        (*op, args)
    }

    /// The same with exactly the fields that the page sends. A resume names its account by
    /// `expect_account_id` alone.
    fn pages_yes(&self, press: &(&'static str, Value), offer: &Value) -> (&'static str, Value) {
        let (op, mut args) = self.yes(press, offer);
        args["by_plan"] = json!(false);
        if args["session"] != "resume" {
            args["account_id"] = json!(self.account.id);
            args["client"] = json!("codex");
        }
        (op, args)
    }

    /// The old yes, sent for the agent that it `started` and that runs now, is worth nothing and
    /// leaves that agent alone: the stop still stands, so it gets a question of its own. A yes to a
    /// new question about the same press gives one more start.
    async fn starts_no_second(&mut self, started: &Value, offer: &Value) {
        let started = ok(started).clone();
        let mut args = stop(&started);
        args["session"] = json!("new");
        let press = ("agent.relaunch", args);
        let old = self.press(&self.pages_yes(&press, offer)).await;
        assert!(self.launches.try_recv().is_err(), "one yes starts once");
        assert_ne!(self.unknown(&old), *offer, "the old yes came back: {old}");
        let terminal = &started["terminal"];
        let generation = terminal["generation"].as_u64().unwrap();
        assert!(
            terminal_generation(&self.core, terminal, generation).is_some(),
            "a yes that does not hold ended the agent: {old}"
        );
        let asked = self.press(&press).await;
        self.asks_about(&asked, OFFER);
        let fresh = &asked["error"]["details"][OFFER]["offer_id"];
        assert_ne!(fresh, offer, "{asked}");
        let again = self.press(&self.pages_yes(&press, fresh)).await;
        self.started_once(&again);
    }

    fn started_once(&self, answer: &Value) -> Launch {
        ok(answer);
        let launch = self.launches.recv_timeout(BOUND).unwrap();
        assert!(self.launches.try_recv().is_err(), "one press starts once");
        began_once(&self.core, self.begun, answer);
        launch
    }
}

async fn can_go_on(core: &Core, role: &Value) {
    wait("the Codex rollout is resumable", || {
        (adapter(core, &role["terminal"])?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_after_the_stop_asks_and_codex_says_used_up() {
    for road in ROADS {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        scene.says(100);
        let asked = scene.program.questions();
        let press = scene.args(road);
        let answer = scene.press(&press).await;
        scene.nothing_starts(&answer);
        let details = &answer["error"]["details"];
        assert_eq!(
            details["reason"], "vendor_limit_reached",
            "{road:?}: {answer}"
        );
        assert!(
            details["confirm_full_limit"]["read_at"].is_string(),
            "{road:?}: {answer}"
        );
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_after_the_stop_asks_once_and_starts_at_once_with_room() {
    for road in ROADS {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        let asked = scene.program.questions();
        let press = scene.args(road);
        let answer = scene.press(&press).await;
        let launch = scene.started_once(&answer);
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");
        if road == Road::Resume {
            assert_eq!(launch.session, scene.first.session);
            assert!(
                first_message(&launch).unwrap().contains("ade mail inbox"),
                "room lets the letter go along: {:?}",
                launch.args
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_asked_for_after_the_stop_starts_at_once_without_another_question() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let at = now();
    after(at).await;
    answered(&scene.core, &scene.account, 20, Some(at + HOUR), now());
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let answer = scene.press(&press).await;
    let launch = scene.started_once(&answer);
    assert_eq!(scene.program.questions(), asked);
    assert!(first_message(&launch).unwrap().contains("ade mail inbox"));
}

/// Codex was asked before the stop and answered after it. The question counts, not the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_to_a_question_from_before_the_stop_lets_no_press_through() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    {
        let shared = scene.core.service().store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let mut row = store.account(&scene.account.id).unwrap().unwrap();
        let asked_at = store.limits_asked_at(&row.account.id).unwrap().unwrap();
        let mut late = row.account.limits.clone().unwrap();
        late.read_at = timestamp(now());
        let saved = store.save_limit_answer(&mut row, late, None, asked_at, now());
        assert!(saved.unwrap(), "the answer after the stop is not stored");
    }
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let answer = scene.press(&press).await;
    scene.unknown(&answer);
    assert_eq!(scene.program.questions() - asked, 1);
}

async fn asks_the_person(failure: Failure) {
    for road in ROADS {
        let mut scene = Scene::new(failure).await;
        scene.program.fail(&scene.account);
        let asked = scene.program.questions();
        let press = scene.args(road);
        let pressed = Instant::now();
        let answer = scene.press(&press).await;
        let waited = pressed.elapsed();
        println!("ADE1105 {road:?}: the question to the person came after {waited:?}");
        assert!(
            waited < PRESSED_CHARGE_WAIT + Duration::from_secs(2),
            "{road:?}: the press asks Codex once and does not wait for its end: {waited:?}"
        );
        let offer = scene.unknown(&answer);
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");

        let yes = scene.yes(&press, &offer);
        let answer = scene.press(&yes).await;
        let launch = scene.started_once(&answer);
        if road == Road::Resume {
            assert_eq!(launch.session, scene.first.session);
            assert!(
                launch
                    .args
                    .last()
                    .unwrap()
                    .contains(&crate::agents::open_wait::read_mail(1)),
                "the confirmed Codex resume must bring its pending letter: {:?}",
                launch.args
            );
        }
        scene.starts_no_second(&answer, &offer).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_after_the_stop_asks_the_person_when_the_question_fails() {
    asks_the_person(Failure::NoNetwork).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_after_the_stop_asks_the_person_when_codex_is_silent() {
    asks_the_person(Failure::Silent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_press_while_codex_is_asked_starts_nothing_and_asks_no_second_time() {
    let mut scene = Scene::new(Failure::Silent).await;
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let mut other = scene.core.owner().await;
    let (op, args) = press.clone();
    let first = tokio::spawn(async move { other.mutation(op, args, Uuid::now_v7()).await });
    wait("Codex is asked", || {
        (scene.program.questions() > asked).then_some(())
    })
    .await;
    let second = tokio::time::timeout(Duration::from_secs(2), scene.press(&press))
        .await
        .expect("the second press is answered at once");
    assert!(
        !first.is_finished(),
        "the second press waited for the first one: {second}"
    );
    scene.nothing_starts(&second);
    assert_eq!(second["error"]["code"], "op_in_progress", "{second}");
    assert_eq!(second["error"]["details"]["reason"], "start_under_way");
    let first = first.await.unwrap();
    scene.unknown(&first);
    assert_eq!(scene.program.questions() - asked, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_core_closes_its_store_during_a_silent_pressed_codex_question() {
    let mut scene = Scene::new(Failure::Silent).await;
    let reading = super::late_press::stored(&scene.core, &scene.account);
    assert_eq!(reading["reading"]["windows"][0]["used_percent"], 20);
    assert_one_letter(&scene.core, &scene.worker);

    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let (op, args) = scene.args(Road::Resume);
    let mut owner = scene.team.owner;
    // Start the press without waiting for its reply. The fixture counts the request at Codex.
    owner.id += 1;
    owner
        .send(&json!({"t":"req","id":owner.id,"op":op,"args":args,"op_id":Uuid::now_v7()}))
        .await;
    wait("the pressed quota question reached Codex", || {
        (scene.program.questions() > asked).then_some(())
    })
    .await;
    drop(owner);

    let stopping = Instant::now();
    let stopped = scene.core.lifetime.stop(BOUND).unwrap();
    let elapsed = stopping.elapsed();
    // Join only after a graceful stop. The forced stop has already used the fixture's budget.
    let core_thread = scene.core.thread.take().unwrap();
    let closed = scene
        .core
        .trace
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|event| event.stage == Stage::Core("store.closed"));
    println!(
        "ADE-1231: {stopped:?} after {elapsed:?}. {}",
        scene.core.stop_steps()
    );
    assert!(
        closed,
        "the store did not close during the silent pressed Codex question"
    );
    assert_eq!(stopped, Stopped::Graceful, "core stop took {elapsed:?}");
    core_thread.join().unwrap().unwrap();

    start_again(&mut scene.core);
    drop(scene.core.owner().await);
    assert_eq!(
        super::late_press::stored(&scene.core, &scene.account),
        reading,
        "reopening lost or replaced the last saved quota reading"
    );
    assert_one_letter(&scene.core, &scene.worker);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_core_closes_its_store_during_a_silent_codex_gate_clock_question() {
    let (mut core, program, launches, mut team) = Scene::ready(Failure::Silent).await;
    let (account, _, _) = team.codex(&core, &launches).await;
    // Give the clock a plan gate and a reading old enough to ask about at its next check.
    plan(&core, &team.project, &[(&account, None)], &[], false);
    let asked = program.questions();
    program.fail(&account);
    account.reading_at(&core, 20, now() + HOUR, now() - HOUR);
    let reading = super::late_press::stored(&core, &account);
    core.service().pty.gates_due(&account.id, now());
    wait("the gate clock quota question reached Codex", || {
        (program.questions() > asked).then_some(())
    })
    .await;

    // This hook runs after check_account's quota read and before enforcement, while
    // check_account still owns its outer store handle.
    let gate = crate::pty::tests_hook::park_at("before account gate reads", &account.id);
    drop(team);
    let lifetime = core.lifetime.clone();
    let trace = core.trace.clone();
    let since = trace.0.lock().unwrap().len();
    let stop = tokio::task::spawn_blocking(move || {
        let stopping = Instant::now();
        let stopped = lifetime.stop(BOUND);
        (stopped, stopping.elapsed())
    });
    let close = tokio::spawn(async move {
        wait(
            "the store close attempt during the gate clock check",
            || {
                trace.0.lock().unwrap()[since..]
                    .iter()
                    .find_map(|event| match event.stage {
                        Stage::Core("store.closed") => Some(true),
                        Stage::Core("store.close_unconfirmed") => Some(false),
                        _ => None,
                    })
            },
        )
        .await
    })
    .await;
    let gate_ran = if matches!(close, Ok(false)) {
        gate.parks_within(BOUND)
    } else {
        gate.parks_within(Duration::ZERO)
    };
    gate.open();
    let (stopped, elapsed) = stop.await.unwrap();
    let core_thread = core.thread.take().unwrap();
    println!(
        "ADE-1231 gate clock: {stopped:?} after {elapsed:?}, enforcement reached: {gate_ran}. {}",
        core.stop_steps()
    );
    assert!(
        close.unwrap(),
        "the store did not close during the silent Codex gate clock question"
    );
    assert_eq!(
        stopped.unwrap(),
        Stopped::Graceful,
        "core stop took {elapsed:?}"
    );
    core_thread.join().unwrap().unwrap();
    assert!(
        !gate_ran,
        "the gate clock entered enforcement after the cut read"
    );

    start_again(&mut core);
    drop(core.owner().await);
    assert_eq!(
        super::late_press::stored(&core, &account),
        reading,
        "reopening lost or replaced the last saved quota reading"
    );
}

/// The person stops the agent while Codex is asked, and presses once more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_after_a_stop_is_not_told_that_the_stopped_one_is_under_way() {
    let mut scene = Scene::new(Failure::Silent).await;
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let mut other = scene.core.owner().await;
    let (op, args) = press.clone();
    let first = tokio::spawn(async move { other.mutation(op, args, Uuid::now_v7()).await });
    wait("Codex is asked", || {
        (scene.program.questions() > asked).then_some(())
    })
    .await;
    // The next press waits for the rest of the first one's term and can have one of its own.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let stop = json!({"role_id": press.1["role_id"], "expect_generation": 1, "grace_ms": 0});
    ok(&scene.press(&("agent.stop", stop)).await);
    let second = scene.press(&press).await;
    scene.unknown(&second);
    let first = first.await.unwrap();
    assert_eq!(first["error"]["code"], "interrupted", "{first}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_core_rechecks_store_close_while_a_handle_is_held() {
    const WAIT_BEGIN: &str = "store.close_wait_begin";
    const WAIT_END: &str = "store.close_wait_end";

    for (release_at_wait, expected) in [(true, "store.closed"), (false, "store.close_unconfirmed")]
    {
        let mut core = Core::start(FakeContainment::Cgroup);
        drop(core.owner().await);
        let held = core.service().store_handle().unwrap();
        let lifetime = core.lifetime.clone();
        let stopping = tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            (lifetime.stop(BOUND), started.elapsed())
        });

        wait("the close reaches the store handle's release point", || {
            core.trace
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|event| {
                    event.stage == Stage::Core("store.close_unconfirmed")
                        || (release_at_wait && event.stage == Stage::Core(WAIT_BEGIN))
                })
                .then_some(())
        })
        .await;
        drop(held);

        let (stopped, elapsed) = stopping.await.unwrap();
        let core_thread = core.thread.take().unwrap();
        let steps = core.stop_steps();
        println!(
            "ADE-1231 store recheck, release at wait {release_at_wait}: {stopped:?} after {elapsed:?}. {steps}"
        );
        let trace = core.trace.0.lock().unwrap();
        let close = trace.iter().find(|event| {
            matches!(
                event.stage,
                Stage::Core("store.closed" | "store.close_unconfirmed")
            )
        });
        assert_eq!(
            close.map(|event| &event.stage),
            Some(&Stage::Core(expected)),
            "store close with release at wait {release_at_wait}: {steps}"
        );
        assert_eq!(stopped.unwrap(), Stopped::Graceful, "{steps}");
        let waited = |stage| {
            trace
                .iter()
                .find(|event| event.stage == Stage::Core(stage))
                .unwrap()
                .at
        };
        let (began, ended) = (waited(WAIT_BEGIN), waited(WAIT_END));
        assert!(began <= ended && ended <= close.unwrap().at, "{steps}");
        if !release_at_wait {
            assert!(ended - began >= Duration::from_secs(1), "{steps}");
        }
        drop(trace);
        core_thread.join().unwrap().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_holds_for_its_own_stop_and_ends_with_a_newer_answer() {
    for newer_stop in [true, false] {
        let (mut scene, another) = Scene::with_another(Failure::NoNetwork, true).await;
        let (second, launch) = another.unwrap();
        scene.program.fail(&scene.account);
        let press = scene.args(Road::Resume);
        let answer = scene.press(&press).await;
        let offer = scene.unknown(&answer);
        after(now()).await;
        if newer_stop {
            codex_reaches_limit(&scene.core, &scene.account, &second, &launch).await;
        } else {
            let at = now();
            answered(&scene.core, &scene.account, 20, Some(at + HOUR), at);
        }
        let yes = scene.yes(&press, &offer);
        let answer = scene.press(&yes).await;
        println!("ADE1105 newer stop {newer_stop}: {answer}");
        scene.asks_again(&answer);
    }
}

/// The reset and the numbers that the person saw belong to the yes, also at the same stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_ends_with_another_reset_or_other_numbers_at_the_same_stop() {
    for other_reset in [true, false] {
        for road in [Road::Resume, Road::New] {
            let mut scene = Scene::new(Failure::NoNetwork).await;
            scene.program.fail(&scene.account);
            let press = scene.args(road);
            let answer = scene.press(&press).await;
            let offer = scene.unknown(&answer);
            after(now()).await;
            if other_reset {
                scene.names_the_reset(now() + HOUR);
            } else {
                // Its window is over, so it proves neither room nor a used-up limit.
                answered(
                    &scene.core,
                    &scene.account,
                    100,
                    Some(now() - 60_000),
                    now(),
                );
            }
            let yes = scene.yes(&press, &offer);
            let answer = scene.press(&yes).await;
            println!("ADE1105 {road:?}, other reset {other_reset}: {answer}");
            scene.asks_again(&answer);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_starts_once_at_a_stop_with_a_named_reset() {
    for road in [Road::Resume, Road::New] {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        scene.names_the_reset(now() + HOUR);
        scene.program.fail(&scene.account);
        let press = scene.args(road);
        let answer = scene.press(&press).await;
        let offer = scene.unknown(&answer);
        let yes = scene.yes(&press, &offer);
        let answer = scene.press(&yes).await;
        scene.started_once(&answer);
        scene.starts_no_second(&answer, &offer).await;
    }
}

async fn start_another_codex(
    core: &Core,
    owner: &mut Client,
    account: &Account,
    launches: &mpsc::Receiver<Launch>,
) -> (Value, Launch) {
    let project = core.project("another");
    let args = json!({"project_id":project, "role":{"key":"second","title":"second"},
        "client":"codex", "account_id":account.id, "model":"gpt-6.2-sol", "effort":"high",
        "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Fixture brief"});
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&started).clone();
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(account, &launch);
    prove_codex(core, &started["terminal"], &launch, false).await;
    (started, launch)
}

/// A client can name the reset with its stop. Room from before that stop is no newer for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_from_before_a_stop_with_a_named_reset_lets_no_press_through() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    scene.names_the_reset(now() + HOUR);
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let answer = scene.press(&press).await;
    scene.unknown(&answer);
    assert_eq!(scene.program.questions() - asked, 1);
}

/// The person stopped the agent that had come to its limit, and Codex answered after that stop: used
/// up, with this reset. Both stand more than a minute back, so Codex may be asked again, and it
/// would answer the same.
async fn used_up_after_the_stop(stopped: i64, reset: i64, asked: i64) -> Scene {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let answer = json!({"rateLimits":{"limitId":"codex","rateLimitReachedType":"primary",
        "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset/1000}}});
    fs::write(
        scene.account.home.join(CODEX_LIMIT_ANSWER),
        answer.to_string(),
    )
    .unwrap();
    let ended = scene.press(&("agent.stop", stop(&scene.worker))).await;
    ok(&ended);
    let terminal = scene.worker["terminal"].clone();
    wait("the agent is stopped", || {
        terminal_generation(&scene.core, &terminal, 1)
            .is_none()
            .then_some(())
    })
    .await;
    scene.stopped_at(stopped);
    answered(&scene.core, &scene.account, 100, Some(reset), asked);
    scene
}

/// Only room ends a stop: an answer from after it that proves none leaves the question to a person,
/// also when the agent was stopped before that answer. Its reset had passed before it, so the answer
/// names no reset to come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_without_proof_of_room_does_not_end_the_stop_of_a_stopped_agent() {
    let at = now();
    let mut scene = used_up_after_the_stop(at - 130_000, at - 80_000, at - 70_000).await;
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let answer = scene.press(&press).await;
    scene.unknown(&answer);
    assert_eq!(scene.program.questions() - asked, 1);
}

/// An answer after the stop named the reset, and that reset has come: the stop is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_with_the_reset_that_a_later_answer_named() {
    let at = now();
    let mut scene = used_up_after_the_stop(at - 130_000, at - 60_000, at - 70_000).await;
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let answer = scene.press(&press).await;
    println!(
        "ADE1105 the named reset has come, Codex was asked {} times: {answer}",
        scene.program.questions() - asked
    );
    scene.started_once(&answer);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_with_the_stopped_account_alone_asks_it_once_and_starts_with_room() {
    for road in PLANNED {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        let team = &scene.team.project;
        plan(&scene.core, team, &[(&scene.account, None)], &[], false);
        let asked = scene.program.questions();
        let press = scene.planned(road);
        let answer = scene.press(&press).await;
        scene.started_once(&answer);
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_with_the_stopped_account_alone_starts_nothing_once_it_is_used_up() {
    for road in PLANNED {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        let team = &scene.team.project;
        plan(&scene.core, team, &[(&scene.account, None)], &[], false);
        scene.says(100);
        let asked = scene.program.questions();
        let press = scene.planned(road);
        let answer = scene.press(&press).await;
        println!("ADE1105 {road:?} at a used-up limit: {answer}");
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");
        if road.by_plan() {
            // Who says "by the plan" is refused at a used-up limit and gets no question about it.
            scene.nothing_starts(&answer);
            let details = &answer["error"]["details"];
            assert!(details["confirm_full_limit"].is_null(), "{answer}");
            assert!(details[OFFER].is_null(), "{answer}");
        } else {
            scene.asks_about(&answer, "confirm_full_limit");
        }
    }
}

async fn a_plan_asks_the_person(failure: Failure) {
    for road in PLANNED {
        let mut scene = Scene::new(failure).await;
        let team = &scene.team.project;
        plan(&scene.core, team, &[(&scene.account, None)], &[], false);
        scene.program.fail(&scene.account);
        let asked = scene.program.questions();
        let press = scene.planned(road);
        let answer = scene.press(&press).await;
        println!("ADE1105 {road:?} without an answer: {answer}");
        scene.asks_about(&answer, OFFER);
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");

        let offer = answer["error"]["details"][OFFER]["offer_id"].clone();
        let mut yes = scene.yes(&press, &offer);
        yes.1.as_object_mut().unwrap().remove("by_plan");
        if yes.0 == "agent.start" {
            yes.1["account_id"] = json!(scene.account.id);
        }
        let answer = scene.press(&yes).await;
        scene.started_once(&answer);
        scene.starts_no_second(&answer, &offer).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_with_the_stopped_account_alone_asks_the_person_when_the_question_fails() {
    a_plan_asks_the_person(Failure::NoNetwork).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_with_the_stopped_account_alone_asks_the_person_when_codex_is_silent() {
    a_plan_asks_the_person(Failure::Silent).await;
}

/// The plan takes the next account with room, as it does for every account whose limit it does not
/// know. A press that names the first account stays with it and asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_goes_on_to_its_second_account_when_the_stopped_one_shows_no_room() {
    for (failure, used_up) in [
        (Failure::NoNetwork, false),
        (Failure::Silent, false),
        (Failure::NoNetwork, true),
    ] {
        for road in [Planned::Unnamed, Planned::ByPlan, Planned::Named] {
            let mut scene = Scene::new(failure).await;
            let second = Account::create_codex(&mut scene.team.owner, "codex-two").await;
            second.catalogue(&["gpt-6.2-sol"]);
            let at = now();
            answered(&scene.core, &second, 60, Some(at + HOUR), at);
            let accounts = [(&scene.account, None), (&second, None)];
            plan(&scene.core, &scene.team.project, &accounts, &[], false);
            if used_up {
                scene.says(100);
            } else {
                scene.program.fail(&scene.account);
            }
            let asked = scene.program.questions();
            let press = scene.planned(road);
            let answer = scene.press(&press).await;
            println!("ADE1105 {road:?} beside a second account, used up {used_up}: {answer}");
            assert_eq!(scene.program.questions() - asked, 1, "{road:?}");
            if road == Planned::Named {
                let offer = if used_up { "confirm_full_limit" } else { OFFER };
                scene.asks_about(&answer, offer);
                continue;
            }
            let launch = scene.started_once(&answer);
            assert_eq!(
                launch.env.get(OsStr::new("CODEX_HOME")),
                Some(second.home.as_os_str()),
                "started without a question: {road:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_no_person_pressed_keeps_its_gates_after_the_stop() {
    let scene = Scene::new(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let service = scene.core.service();
    let (id, project) = (scene.account.id.clone(), scene.team.project.clone());
    std::thread::spawn(move || {
        let passed = service.check_start_gates(&id, Some(&project), Gates::Strict);
        assert!(passed.is_ok(), "{passed:?}");
    })
    .join()
    .unwrap();
    assert_eq!(scene.program.questions(), asked);
}

/// Nobody can ask such an account, as every Claude Code account on Windows, and work past its plan
/// may cost money: a used-up limit and an unknown one both put the question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_claude_that_nobody_can_ask_puts_the_question_where_it_may_cost_money() {
    for used_up in [true, false] {
        for resume in [true, false] {
            let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
            let mut team = Team::start(&core).await;
            let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
            let terms = json!({"account_id":account.id, "overage":"unknown"});
            ok(&team.owner.req("account.update", terms).await);
            if used_up {
                account.reading(&core, 100, now() + HOUR);
            }
            {
                let shared = core.service().store_handle().unwrap();
                let row = shared.lock().unwrap().account(&account.id).unwrap();
                assert!(crate::supervisor::duty::cannot_be_asked(&row.unwrap()));
            }
            let (op, mut args) = if resume {
                let mut args = stop(&worker);
                args["session"] = json!("resume");
                ("agent.relaunch", args)
            } else {
                let args = json!({"project_id":team.project,
                    "role":{"key":"other","title":"other"}, "client":"claude_code",
                    "account_id":account.id, "cwd":{"kind":"project"}, "control":{"set":"worker"}});
                ("agent.start", args)
            };
            let owner = &mut team.owner;
            let begun = || starts(&core, 0).len();
            let before = begun();
            let asked = owner.mutation(op, args.clone(), Uuid::now_v7()).await;
            began_nothing(&core, before, &asked);
            println!("ADE1105 used up {used_up}, resume {resume}: {asked}");
            assert_eq!(asked["ok"], false, "started without a question: {asked}");
            assert!(
                core.launches.try_recv().is_err(),
                "started without a question"
            );
            let details = &asked["error"]["details"];
            let (field, mut yes) = if used_up {
                let field = "confirm_full_limit";
                (field, json!({"read_at":details[field]["read_at"]}))
            } else {
                (OFFER, json!({"offer_id":details[OFFER]["offer_id"]}))
            };
            assert_eq!(details[field]["may_charge_extra"], true, "{asked}");
            yes["confirm_extra_charge"] = json!(true);
            args[field] = yes;
            args["expect_account_id"] = json!(account.id);
            let started = owner.mutation(op, args.clone(), Uuid::now_v7()).await;
            core.launches.recv_timeout(BOUND).unwrap();
            began_once(&core, before, &started);
            let started = ok(&started).clone();
            let before = begun();
            if used_up {
                let again = owner.mutation(op, args, Uuid::now_v7()).await;
                assert_eq!(again["ok"], false, "one yes starts once: {again}");
                assert!(core.launches.try_recv().is_err(), "one yes starts once");
                began_nothing(&core, before, &again);
                continue;
            }
            // The old yes for the agent that runs now, and then a new question about that press.
            let op = "agent.relaunch";
            let mut next = stop(&started);
            next["session"] = json!("new");
            next["account_id"] = json!(account.id);
            next["client"] = json!("claude_code");
            let mut old = next.clone();
            old["by_plan"] = json!(false);
            old[OFFER] = args[OFFER].clone();
            old["expect_account_id"] = json!(account.id);
            let old = owner.mutation(op, old, Uuid::now_v7()).await;
            assert!(core.launches.try_recv().is_err(), "one yes starts once");
            let asks =
                |answer: &Value| question(answer, &account, "claude-stopped", Settled::Account);
            assert_ne!(
                asks(&old),
                args[OFFER]["offer_id"],
                "the old yes came back: {old}"
            );
            let terminal = &started["terminal"];
            let generation = terminal["generation"].as_u64().unwrap();
            assert!(terminal_generation(&core, terminal, generation).is_some());
            let asked = owner.mutation(op, next.clone(), Uuid::now_v7()).await;
            assert!(
                core.launches.try_recv().is_err(),
                "started without a question"
            );
            let fresh = asks(&asked);
            began_nothing(&core, before, &asked);
            next[OFFER] = json!({"offer_id":fresh, "confirm_extra_charge":true});
            next["by_plan"] = json!(false);
            next["expect_account_id"] = json!(account.id);
            let answer = owner.mutation(op, next, Uuid::now_v7()).await;
            ok(&answer);
            core.launches.recv_timeout(BOUND).unwrap();
            assert!(core.launches.try_recv().is_err(), "one yes starts once");
            began_once(&core, before, &answer);
            println!("ADE1105 used up {used_up}, resume {resume}: one more start by its own yes");
        }
    }
}

/// adehq asks Claude Code only on a claude.ai sign-in that it has seen. Without one the old numbers
/// stay, and after a stop they prove nothing: the press puts the question where it may cost money.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_claude_whose_sign_in_gives_no_limits_does_not_go_by_room_from_before_the_stop()
{
    for (state, method) in [("signed_in", Some("oauth_token")), ("unknown", None)] {
        for (overage, resume) in [("unknown", true), ("unknown", false), ("none", true)] {
            let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
            let mut team = Team::start(&core).await;
            let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
            fs::remove_file(account.home.join("remote-settings.json")).unwrap();
            let terms = json!({"account_id":account.id, "overage":overage});
            ok(&team.owner.req("account.update", terms).await);
            account.reading_at(&core, 20, now() + HOUR, now() - 60_000);
            {
                let shared = core.service().store_handle().unwrap();
                let mut store = shared.lock().unwrap();
                let mut row = store.account(&account.id).unwrap().unwrap();
                row.account.sign_in.state = serde_json::from_value(json!(state)).unwrap();
                row.account.sign_in.method = method.map(str::to_owned);
                let change = crate::store::Change::PutAccount(&row);
                store.apply(&[change]).unwrap();
                assert!(!row.reads_undated_limits(), "nobody reads its limits");
            }
            let (op, args) = if resume {
                let mut args = stop(&worker);
                args["session"] = json!("resume");
                ("agent.relaunch", args)
            } else {
                let args = json!({"project_id":team.project,
                    "role":{"key":"other","title":"other"}, "client":"claude_code",
                    "account_id":account.id, "cwd":{"kind":"project"}, "control":{"set":"worker"}});
                ("agent.start", args)
            };
            let answer = team.owner.mutation(op, args, Uuid::now_v7()).await;
            println!("ADE1105 sign-in {state}, {overage}, resume {resume}: {answer}");
            if overage == "none" {
                ok(&answer);
                core.launches.recv_timeout(BOUND).unwrap();
                continue;
            }
            assert_eq!(answer["ok"], false, "started without a question: {answer}");
            assert!(
                core.launches.try_recv().is_err(),
                "started without a question"
            );
            let details = &answer["error"]["details"];
            assert_eq!(details[OFFER]["may_charge_extra"], true, "{answer}");
        }
    }
}

/// The stop ends with a good turn of the agent that came to it: one yes, that turn, and the next
/// press asks nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_claude_after_a_yes_and_a_good_turn_of_that_agent_asks_nobody() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
    let terms = json!({"account_id":account.id, "overage":"unknown"});
    ok(&team.owner.req("account.update", terms).await);
    let mut args = stop(&worker);
    args["session"] = json!("resume");
    let owner = &mut team.owner;
    let asked = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let offer = &asked["error"]["details"][OFFER]["offer_id"];
    assert!(offer.is_string(), "started without a question: {asked}");
    args[OFFER] = json!({"offer_id":offer, "confirm_extra_charge":true});
    args["expect_account_id"] = json!(account.id);
    let started = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let resumed = ok(&started).clone();
    let launch = core.launches.recv_timeout(BOUND).unwrap();
    let terminal = &resumed["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, true).await;
    let prompt = json!({"hook_event_name":"UserPromptSubmit", "session_id":launch.session,
        "prompt":"Go on"});
    hook(&mut peer, terminal, "UserPromptSubmit", prompt).await;
    let end = json!({"hook_event_name":"Stop", "session_id":launch.session});
    hook(&mut peer, terminal, "Stop", end).await;
    wait("the good turn", || {
        let state = adapter(&core, terminal)?;
        (state["binding"]["state"] == "waiting_input" && state["turn"]["done_at"].is_i64())
            .then_some(())
    })
    .await;
    let mut args = stop(&resumed);
    args["session"] = json!("resume");
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    println!("ADE1105 after a good turn of Claude Code: {answer}");
    assert_eq!(answer["ok"], true, "a good turn did not end the stop");
    core.launches.recv_timeout(BOUND).unwrap();
}

/// One yes is for one start, also where nobody can ask Claude Code. Until the agent has had a turn
/// the next press asks again; after a good turn on the letter that went with the yes it does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_claude_after_a_yes_asks_again_until_that_agent_has_had_a_turn() {
    for (ended, works) in [(false, false), (true, false), (false, true)] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::start(&core).await;
        let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
        let terms = json!({"account_id":account.id, "overage":"unknown"});
        ok(&team.owner.req("account.update", terms).await);
        if works {
            let args = team.assignment(&worker, "Count the rows").await;
            ok(&dispatch(&mut team.owner, args).await);
        }
        let owner = &mut team.owner;
        let mut args = stop(&worker);
        args["session"] = json!("resume");
        let asked = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        let first = asked["error"]["details"][OFFER]["offer_id"].clone();
        assert!(first.is_string(), "started without a question: {asked}");
        let yes = |mut args: Value, offer: &Value| {
            args[OFFER] = json!({"offer_id":offer, "confirm_extra_charge":true});
            args["expect_account_id"] = json!(account.id);
            args
        };
        let started = owner
            .mutation("agent.relaunch", yes(args, &first), Uuid::now_v7())
            .await;
        let resumed = ok(&started).clone();
        let launch = core.launches.recv_timeout(BOUND).unwrap();
        let terminal = &resumed["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, true).await;
        let mut args = stop(&resumed);
        if works {
            let told = first_message(&launch).unwrap();
            assert!(told.contains("ade mail inbox"), "{told}");
            let prompt = json!({"hook_event_name":"UserPromptSubmit",
                "session_id":launch.session, "prompt":told});
            hook(&mut peer, terminal, "UserPromptSubmit", prompt).await;
            let end = json!({"hook_event_name":"Stop", "session_id":launch.session});
            hook(&mut peer, terminal, "Stop", end).await;
            wait("the good turn", || {
                let state = adapter(&core, terminal)?;
                (state["binding"]["state"] == "waiting_input" && state["turn"]["done_at"].is_i64())
                    .then_some(())
            })
            .await;
        } else if ended {
            ok(&owner
                .mutation("agent.stop", args.clone(), Uuid::now_v7())
                .await);
            wait("the end of the agent", || {
                terminal_generation(&core, terminal, 2)
                    .is_none()
                    .then_some(())
            })
            .await;
        }
        args["session"] = json!("resume");
        let again = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        println!("ADE1105 Claude Code after the yes, ended {ended}, a turn {works}: {again}");
        if works {
            assert_eq!(again["ok"], true, "a good turn did not end the stop");
            core.launches.recv_timeout(BOUND).unwrap();
            continue;
        }
        assert_eq!(again["ok"], false, "started without a question: {again}");
        let offer = &again["error"]["details"][OFFER];
        assert_eq!(offer["may_charge_extra"], true, "{again}");
        let offer = &offer["offer_id"];
        assert_ne!(*offer, first, "{again}");
        let old = owner
            .mutation("agent.relaunch", yes(args.clone(), &first), Uuid::now_v7())
            .await;
        assert_eq!(old["ok"], false, "one yes started two agents: {old}");
        assert!(core.launches.try_recv().is_err(), "one yes starts once");
        let started = owner
            .mutation("agent.relaunch", yes(args, offer), Uuid::now_v7())
            .await;
        assert_eq!(started["ok"], true, "a fair yes was refused: {started}");
        core.launches.recv_timeout(BOUND).unwrap();
        assert!(core.launches.try_recv().is_err(), "one yes starts once");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_brings_two_held_letters_in_one_confirmed_resume() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    // The first dispatch already occupies the role. A note can arrive beside it.
    let note = json!({"project_id":scene.team.project, "kind":"note",
        "to":{"kind":"role","role_id":scene.worker["role"]["id"]},"text":"Second held letter"});
    let given = scene
        .team
        .owner
        .mutation("mail.send", note, Uuid::now_v7())
        .await;
    assert!(ok(&given)["message"]["id"].is_string(), "{given}");
    assert_eq!(
        given["result"]["message"]["delivery"]["state"], "queued",
        "{given}"
    );
    assert!(scene.launches.try_recv().is_err());
    scene.program.fail(&scene.account);
    let press = scene.args(Road::Resume);
    let reply = scene.press(&press).await;
    let offer = scene.unknown(&reply);
    let yes = scene.pages_yes(&press, &offer);
    let started = scene.press(&yes).await;
    let launch = scene.started_once(&started);
    assert_eq!(launch.session, scene.first.session);
    let prompt = launch.args.last().unwrap();
    assert!(
        prompt.contains(&crate::agents::open_wait::read_mail(2)),
        "one resume must bring both held letters: {:?}",
        launch.args
    );
    assert_eq!(prompt.matches("ade mail inbox").count(), 1);
    let (mut receiver, _) = scene.core.capability(&launch).await;
    let inbox = receiver.req("mail.inbox", json!({})).await;
    let messages = ok(&inbox)["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{inbox}");
    assert_ne!(messages[0]["id"], messages[1]["id"], "{inbox}");
    let ack = json!({"message_ids":[messages[0]["id"],messages[1]["id"]]});
    ok(&receiver.req("mail.ack", ack).await);
    let inbox = receiver.req("mail.inbox", json!({})).await;
    assert_eq!(ok(&inbox)["messages"], json!([]), "{inbox}");
    let replay = scene.press(&yes).await;
    assert_eq!(replay["ok"], false, "{replay}");
    assert!(scene.launches.try_recv().is_err(), "one yes starts once");
}
