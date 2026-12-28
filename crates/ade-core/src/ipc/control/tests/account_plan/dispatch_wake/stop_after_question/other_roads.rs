//! The other ways of a person to put work on the account whose room was asked for before the stop.
//! None of them passes that stop: the account is asked once more, room in the answer lets the press
//! go on, and without it the press is refused before anybody is stopped.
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
    /// Codex gives no answer to the press, or has a full window, so the press is refused with the
    /// account and the reason, once Codex has been asked, and nothing has started.
    async fn refuses(&mut self, way: Way, (op, args): (&'static str, Value)) -> Value {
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
        self.starts_nothing_there(way, launch);
        let answer = tokio::time::timeout(BOUND, pressed).await;
        let answer = answer.expect("the press is answered").unwrap();
        println!("ADE1108 {way:?}: {answer}");
        if answer["ok"] == true {
            self.starts_nothing_there(way, self.launches.recv_timeout(BOUND).ok());
            panic!("{way:?} was taken on old room and started nothing: {answer}");
        }
        began_nothing(&self.core, self.begun, &answer);
        assert_eq!(answer["error"]["admitted"], false, "{answer}");
        let details = &answer["error"]["details"];
        assert!(details.to_string().contains(&self.account.id), "{answer}");
        for offer in [OFFER, "confirm_full_limit"] {
            assert!(
                details[offer].is_null(),
                "a new question, {way:?}: {answer}"
            );
        }
        assert_eq!(self.program.questions() - asked, 1, "{way:?}");
        answer
    }

    fn starts_nothing_there(&self, way: Way, launch: Option<Launch>) {
        if let Some(launch) = launch {
            let home = launch.env.get(OsStr::new("CODEX_HOME"));
            let there = home == Some(&self.account.home.clone().into_os_string());
            println!(
                "ADE1108 {way:?}: {:?} on the stopped account {there}",
                launch.args
            );
            assert!(!there, "started on old room: {way:?}");
            panic!("{way:?} started on another account");
        }
    }
}

/// The ways of a person to put work on an account beside the direct press.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// A session from the history of the account.
    Past,
    /// A session that worked on another account, where the person says so and where the plan does.
    Session,
    SessionByPlan,
    Move,
    Handover,
    HandoverByPlan,
}

impl Way {
    fn by_plan(self) -> bool {
        matches!(self, Self::SessionByPlan | Self::HandoverByPlan)
    }

    /// The press, and the agent on the other account that it is about.
    async fn press(self, scene: &mut Scene) -> (Option<Guest>, (&'static str, Value)) {
        if self == Self::Past {
            return (None, scene.past_session());
        }
        pack_git(&scene.core, true);
        let guest = Guest::new(scene).await;
        let project = &scene.team.project;
        if self.by_plan() {
            // The plan has the stopped account alone, so the work goes there.
            plan(&scene.core, project, &[(&scene.account, None)], &[], false);
        } else if self == Self::Session {
            // Without a plan no session of Codex goes to another account but by a move.
            let accounts = [(&guest.account, None), (&scene.account, None)];
            plan(&scene.core, project, &accounts, &[], false);
        }
        if self == Self::Move {
            codex_reaches_limit(&scene.core, &guest.account, &guest.role, &guest.launch).await;
            guest.account.reading(&scene.core, 100, now() + HOUR);
            let terminal = &guest.role["terminal"];
            let args = json!({"terminal_id":terminal["id"], "to_account_id":scene.account.id,
                "expect_generation":terminal["generation"]});
            return (Some(guest), ("account.move", args));
        }
        let handover = matches!(self, Self::Handover | Self::HandoverByPlan);
        let mut args = guest.relaunch(if handover { "new" } else { "resume" });
        if handover {
            args["handover"] = json!({"note":"skip", "confirm":false});
        }
        if self.by_plan() {
            args["by_plan"] = json!(true);
        } else {
            args["account_id"] = json!(scene.account.id);
        }
        (Some(guest), ("agent.relaunch", args))
    }
}

impl Scene {
    fn past_session(&self) -> (&'static str, Value) {
        let session = Uuid::now_v7().to_string();
        let dir = self.account.home.join("sessions/2026/01/02");
        fs::create_dir_all(&dir).unwrap();
        let cwd = self.core.root.path().join("team").canonicalize().unwrap();
        let meta = json!({"type":"session_meta",
            "payload":{"id":session, "cwd":cwd, "model_provider":"openai"}});
        fs::write(
            dir.join(format!("rollout-{session}.jsonl")),
            format!("{meta}\n"),
        )
        .unwrap();
        let (op, mut args) = self.args(Road::Start);
        args["resume_past"] = json!({"client":"codex", "session_id":session,
            "account_id":self.account.id});
        (op, args)
    }

    fn still_works(&self, guest: Option<&Guest>, answer: &Value) {
        if let Some(guest) = guest {
            assert!(
                terminal_generation(&self.core, &guest.role["terminal"], 1).is_some(),
                "the old agent is gone: {answer}"
            );
        }
    }
}

/// The room that adehq knows of was asked for before the stop, and Codex says nothing now.
async fn passes_no_stop_on_old_room(way: Way) {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let (guest, press) = way.press(&mut scene).await;
    scene.program.fail(&scene.account);
    let answer = scene.refuses(way, press).await;
    if !way.by_plan() {
        let details = &answer["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_unknown", "{answer}");
    }
    scene.still_works(guest.as_ref(), &answer);
}

/// The same press goes on at once where Codex shows room in the answer.
async fn goes_on_with_room(way: Way) {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    let (_guest, (op, args)) = way.press(&mut scene).await;
    scene.says(20);
    let asked = scene.program.questions();
    let mut owner = scene.core.owner().await;
    let pressed = tokio::spawn(async move { owner.mutation(op, args, Uuid::now_v7()).await });
    let launch = scene.launches.recv_timeout(2 * BOUND);
    if launch.is_err() && pressed.is_finished() {
        panic!("held with room, {way:?}: {}", pressed.await.unwrap());
    }
    let launch = launch.unwrap_or_else(|_| panic!("held with room: {way:?}"));
    let home = launch.env.get(OsStr::new("CODEX_HOME"));
    assert_eq!(home, Some(scene.account.home.as_os_str()), "{way:?}");
    assert_eq!(scene.program.questions() - asked, 1, "{way:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_past_session_passes_no_stop_on_old_room() {
    passes_no_stop_on_old_room(Way::Past).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_taken_to_the_stopped_account_passes_no_stop_on_old_room() {
    passes_no_stop_on_old_room(Way::Session).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_the_plan_takes_there_passes_no_stop_on_old_room() {
    passes_no_stop_on_old_room(Way::SessionByPlan).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_hand_passes_no_stop_on_old_room() {
    passes_no_stop_on_old_room(Way::Move).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_passes_no_stop_on_old_room() {
    passes_no_stop_on_old_room(Way::Handover).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_by_the_plan_passes_no_stop_on_old_room() {
    passes_no_stop_on_old_room(Way::HandoverByPlan).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_goes_on_the_stopped_account_once_it_shows_room() {
    for way in [Way::Past, Way::Session, Way::SessionByPlan] {
        goes_on_with_room(way).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_hand_goes_to_the_stopped_account_once_it_shows_room() {
    goes_on_with_room(Way::Move).await;
}

/// Who cannot be asked for more than this can still wait for it, so the refusal names the time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_at_a_stop_with_a_named_reset_names_that_time() {
    for way in [Way::Past, Way::Session, Way::Move, Way::Handover] {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        let reset = (now() / 1000 + 7200) * 1000;
        scene.names_the_reset(reset);
        let (guest, press) = way.press(&mut scene).await;
        scene.program.fail(&scene.account);
        let answer = scene.refuses(way, press).await;
        let details = &answer["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_reached", "{answer}");
        assert_eq!(details["resets_at"], timestamp(reset), "{answer}");
        scene.still_works(guest.as_ref(), &answer);
    }
}
