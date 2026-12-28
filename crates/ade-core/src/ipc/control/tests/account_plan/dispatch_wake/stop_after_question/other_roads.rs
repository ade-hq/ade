//! The other ways of a person to put work on the account whose room was asked for before the stop.
//! Each of them asks as the direct press does, and nothing starts before the answer or the yes.
use super::*;

/// An agent of the project on another account, which works there with room.
struct Guest {
    account: Account,
    role: Value,
    launch: Launch,
}

impl Guest {
    async fn new(scene: &mut Scene) -> Self {
        let account = Account::create_codex(&mut scene.team.owner, "codex-two").await;
        account.catalogue(&["gpt-6.2-sol"]);
        super::super::super::paid_sign_in::trust_hooks(&scene.core, &scene.account);
        let project = scene.team.project.clone();
        let role = start_codex(&mut scene.team.owner, &project, &account, "guest").await;
        let launch = scene.launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&scene.core, &role["terminal"], &launch, false).await;
        can_go_on(&scene.core, &role).await;
        Self {
            account,
            role,
            launch,
        }
    }

    /// The agent goes on, or is replaced, on the account of the scene.
    fn relaunch(&self, session: &str) -> Value {
        let mut args = stop(&self.role);
        args["session"] = json!(session);
        args
    }
}

impl Scene {
    /// Another agent of the account came back without a letter and has done nothing since.
    pub(super) async fn beside_an_idle_agent(failure: Failure) -> (Self, Value) {
        let (core, program, launches, mut team) = Self::ready(failure).await;
        let (account, worker, first) = team.codex(&core, &launches).await;
        let project = team.project.clone();
        let role = start_codex(&mut team.owner, &project, &account, "idle").await;
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&account, &launch);
        prove_codex(&core, &role["terminal"], &launch, false).await;
        can_go_on(&core, &role).await;
        let (idle, _) = team.resume(&role, &launches).await;
        let scene = Self::stopped(core, (program, launches), team, (account, worker, first)).await;
        (scene, idle)
    }

    /// Codex gives no answer to the press, so the person is asked and nothing has started.
    async fn asks_first(&mut self, road: &str, (op, args): (&'static str, Value)) {
        self.program.fail(&self.account);
        let asked = self.program.questions();
        self.begun = starts(&self.core, 0).len();
        let mut owner = self.core.owner().await;
        // Some presses are answered only once the new agent has proved itself.
        let pressed = tokio::spawn(async move { owner.mutation(op, args, Uuid::now_v7()).await });
        let bound = Instant::now() + 2 * BOUND;
        let mut launch = None;
        while launch.is_none() && !pressed.is_finished() && Instant::now() < bound {
            tokio::time::sleep(Duration::from_millis(10)).await;
            launch = self.launches.try_recv().ok();
        }
        self.starts_nothing_there(road, launch);
        let answer = tokio::time::timeout(BOUND, pressed).await;
        let answer = answer.expect("the press is answered").unwrap();
        println!("ADE1108 {road}: {answer}");
        if answer["ok"] == true {
            self.starts_nothing_there(road, self.launches.recv_timeout(BOUND).ok());
            panic!("{road} was taken without a question and started nothing: {answer}");
        }
        self.unknown(&answer);
        assert_eq!(self.program.questions() - asked, 1, "{road}");
    }

    fn starts_nothing_there(&self, road: &str, launch: Option<Launch>) {
        if let Some(launch) = launch {
            let home = launch.env.get(OsStr::new("CODEX_HOME"));
            let there = home == Some(&self.account.home.clone().into_os_string());
            println!(
                "ADE1108 {road}: {:?} on the stopped account {there}",
                launch.args
            );
            assert!(!there, "started without a question: {road}");
            panic!("{road} started on another account");
        }
    }
}

async fn can_go_on(core: &Core, role: &Value) {
    wait("the Codex rollout is resumable", || {
        (adapter(core, &role["terminal"])?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_past_session_on_the_stopped_account_asks_first() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let session = Uuid::now_v7().to_string();
    let dir = scene.account.home.join("sessions/2026/01/02");
    fs::create_dir_all(&dir).unwrap();
    let cwd = scene.core.root.path().join("team").canonicalize().unwrap();
    let meta = json!({"type":"session_meta",
        "payload":{"id":session, "cwd":cwd, "model_provider":"openai"}});
    fs::write(
        dir.join(format!("rollout-{session}.jsonl")),
        format!("{meta}\n"),
    )
    .unwrap();
    let (op, mut args) = scene.args(Road::Start);
    args["resume_past"] = json!({"client":"codex", "session_id":session,
        "account_id":scene.account.id});
    scene.asks_first("a past session", (op, args)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_a_person_takes_to_the_stopped_account_asks_first() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let guest = Guest::new(&mut scene).await;
    let mut args = guest.relaunch("resume");
    args["account_id"] = json!(scene.account.id);
    let press = ("agent.relaunch", args);
    scene
        .asks_first("a session on another account", press)
        .await;
    assert!(terminal_generation(&scene.core, &guest.role["terminal"], 1).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_hand_to_the_stopped_account_asks_first() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let guest = Guest::new(&mut scene).await;
    codex_reaches_limit(&scene.core, &guest.account, &guest.role, &guest.launch).await;
    guest.account.reading(&scene.core, 100, now() + HOUR);
    let terminal = &guest.role["terminal"];
    let args = json!({"terminal_id":terminal["id"], "expect_generation":terminal["generation"],
        "to_account_id":scene.account.id});
    let press = ("account.move", args);
    scene.asks_first("a move by hand", press).await;
    assert!(terminal_generation(&scene.core, &guest.role["terminal"], 1).is_some());
}

/// The plan has the stopped account alone, so a session on another account goes there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_the_plan_takes_to_the_stopped_account_asks_first() {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let guest = Guest::new(&mut scene).await;
    let project = &scene.team.project;
    plan(&scene.core, project, &[(&scene.account, None)], &[], false);
    let mut args = guest.relaunch("resume");
    args["by_plan"] = json!(true);
    let press = ("agent.relaunch", args);
    scene.asks_first("a session by the plan", press).await;
    assert!(terminal_generation(&scene.core, &guest.role["terminal"], 1).is_some());
}

async fn a_handover_asks_first(road: &str, by_plan: bool) {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    pack_git(&scene.core, true);
    let guest = Guest::new(&mut scene).await;
    let mut args = guest.relaunch("new");
    args["handover"] = json!({"note":"skip", "confirm":false});
    if by_plan {
        let project = &scene.team.project;
        plan(&scene.core, project, &[(&scene.account, None)], &[], false);
        args["by_plan"] = json!(true);
    } else {
        args["account_id"] = json!(scene.account.id);
    }
    scene.asks_first(road, ("agent.relaunch", args)).await;
    assert!(terminal_generation(&scene.core, &guest.role["terminal"], 1).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_to_the_stopped_account_asks_first() {
    a_handover_asks_first("a named handover", false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_that_the_plan_takes_to_the_stopped_account_asks_first() {
    a_handover_asks_first("a handover by the plan", true).await;
}

/// The person gives a letter to an agent that has done nothing since it came back, and nobody is
/// there to be asked. The letter waits, and the agent stays as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_for_an_idle_agent_of_the_stopped_account_waits() {
    let (mut scene, idle) = Scene::beside_an_idle_agent(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let args = scene.team.assignment(&idle, "For the idle agent").await;
    let begun = starts(&scene.core, 0).len();
    let given = dispatch(&mut scene.team.owner, args).await;
    println!("ADE1108 a letter for an idle agent: {given}");
    ok(&given);
    assert!(
        scene.launches.recv_timeout(BOUND).is_err(),
        "started without a question: a letter for an idle agent"
    );
    began_nothing(&scene.core, begun, &given);
    let terminal = &idle["terminal"];
    let generation = terminal["generation"].as_u64().unwrap();
    assert!(terminal_generation(&scene.core, terminal, generation).is_some());
}
