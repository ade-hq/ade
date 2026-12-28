//! A person presses on an account whose room was asked for before an agent stopped at its limit.
use super::{
    failed_read::{Failure, HOUR, Program, after, answered},
    *,
};
use crate::accounts::gate::Gates;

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

struct Scene {
    core: Core,
    program: Program,
    launches: mpsc::Receiver<Launch>,
    team: Team,
    account: Account,
    worker: Value,
    first: Launch,
}

impl Scene {
    /// The account showed room. Then its agent stopped at the limit, and a letter waits for it.
    async fn new(failure: Failure) -> Self {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\nvendor_command_timeout_ms = 12000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let (program, launches) = Program::start(&core, failure);
        let mut team = Team::start(&core).await;
        let (account, worker, first) = team.codex(&core, &launches).await;
        let asked_at = now();
        answered(&core, &account, 20, Some(asked_at + HOUR), asked_at);
        after(asked_at).await;
        codex_reaches_limit(&core, &account, &worker, &first).await;
        let args = team
            .assignment(&worker, "Dispatch to Codex at its limit")
            .await;
        let given = dispatch(&mut team.owner, args).await;
        assert!(ok(&given)["assignment_id"].is_string(), "{given}");
        assert!(launches.try_recv().is_err());
        Self {
            core,
            program,
            launches,
            team,
            account,
            worker,
            first,
        }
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

    async fn press(&mut self, (op, args): &(&str, Value)) -> Value {
        let owner = &mut self.team.owner;
        owner.mutation(op, args.clone(), Uuid::now_v7()).await
    }

    fn nothing_starts(&self, answer: &Value) {
        assert!(
            self.launches.try_recv().is_err(),
            "started without a question"
        );
        assert_eq!(answer["ok"], false, "started without a question: {answer}");
    }

    /// The question that says that the limits are unknown.
    fn unknown(&self, answer: &Value) -> Value {
        self.nothing_starts(answer);
        let details = &answer["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
        assert_eq!(details["account_id"], self.account.id, "{answer}");
        assert!(details[OFFER]["offer_id"].is_string(), "{answer}");
        assert_eq!(details[OFFER]["may_charge_extra"], true, "{answer}");
        details[OFFER]["offer_id"].clone()
    }

    fn yes(&self, (op, args): &(&'static str, Value), offer: &Value) -> (&'static str, Value) {
        let mut args = args.clone();
        args["expect_account_id"] = json!(self.account.id);
        args[OFFER] = json!({"offer_id":offer, "confirm_extra_charge":true});
        (*op, args)
    }

    fn started_once(&self, answer: &Value) -> Launch {
        ok(answer);
        let launch = self.launches.recv_timeout(BOUND).unwrap();
        assert!(self.launches.try_recv().is_err(), "one press starts once");
        launch
    }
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
                launch.args.last().unwrap().contains("ade mail inbox"),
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
    assert!(launch.args.last().unwrap().contains("ade mail inbox"));
}

async fn asks_the_person(failure: Failure) {
    for road in ROADS {
        let mut scene = Scene::new(failure).await;
        scene.program.fail(&scene.account);
        let asked = scene.program.questions();
        let press = scene.args(road);
        let pressed = Instant::now();
        let answer = scene.press(&press).await;
        assert!(
            pressed.elapsed() < Duration::from_secs(10),
            "{road:?}: the press waits its five seconds and not for Codex"
        );
        let offer = scene.unknown(&answer);
        assert_eq!(scene.program.questions() - asked, 1, "{road:?}");

        let yes = scene.yes(&press, &offer);
        let answer = scene.press(&yes).await;
        let launch = scene.started_once(&answer);
        if road == Road::Resume {
            assert_eq!(
                launch.args.last(),
                Some(&scene.first.session),
                "Codex must receive no first prompt at its limit: {:?}",
                launch.args
            );
        }
        let again = scene.press(&yes).await;
        assert_eq!(again["ok"], false, "{road:?}: one yes starts once: {again}");
        assert!(scene.launches.try_recv().is_err(), "one yes starts once");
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
    let second = scene.press(&press).await;
    let first = first.await.unwrap();
    scene.nothing_starts(&second);
    scene.unknown(&first);
    assert_eq!(scene.program.questions() - asked, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_holds_for_its_own_stop_and_ends_with_a_newer_answer() {
    for newer_stop in [true, false] {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        let owner = &mut scene.team.owner;
        let second =
            start_codex_past_the_limit(&scene.core, owner, &scene.account, &scene.launches);
        let (second, launch) = second.await;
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
        scene.nothing_starts(&answer);
        let details = &answer["error"]["details"];
        assert_eq!(
            details["reason"], "unknown_limit_offer_changed",
            "newer stop {newer_stop}: {answer}"
        );
    }
}

/// Another agent of the account that works, while the first one stands at the limit.
async fn start_codex_past_the_limit(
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
    // Its start has asked Codex. Put back what was known before the first stop.
    let since = {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let waits = store.undated_limit_waits().unwrap();
        waits.iter().map(|wait| wait.since).min().unwrap()
    };
    answered(core, account, 20, Some(since + HOUR), since - 1);
    (started, launch)
}

/// A client can name the reset with its stop. Room from before that stop is no newer for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_from_before_a_stop_with_a_named_reset_lets_no_press_through() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    {
        let shared = scene.core.service().store_handle().unwrap();
        let _store = shared.lock().unwrap();
        let changed = scene.core.db().execute(
            "UPDATE generations
             SET launch = json_set(launch, '$.adapter.binding.limit.resets_at', ?2)
             WHERE terminal_id = ?1",
            params![
                scene.worker["terminal"]["id"].as_str().unwrap(),
                timestamp(now() + HOUR)
            ],
        );
        assert_eq!(changed.unwrap(), 1);
    }
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let press = scene.args(Road::Resume);
    let answer = scene.press(&press).await;
    scene.unknown(&answer);
    assert_eq!(scene.program.questions() - asked, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_no_person_pressed_keeps_its_gates_after_the_stop() {
    let scene = Scene::new(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let asked = scene.program.questions();
    let service = scene.core.service();
    let (id, project) = (scene.account.id.clone(), scene.team.project.clone());
    std::thread::spawn(move || {
        for gates in [
            Gates::Strict,
            Gates::StrictHandover,
            Gates::Asked,
            Gates::AskedOnOwn,
        ] {
            let passed = service.check_start_gates(&id, Some(&project), gates);
            assert!(passed.is_ok(), "{gates:?}: {passed:?}");
        }
    })
    .join()
    .unwrap();
    assert_eq!(scene.program.questions(), asked);
}
